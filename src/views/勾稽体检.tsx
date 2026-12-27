import { useEffect, useRef, useState } from 'react'
import type { Props } from '../Stage'
import { call } from '../Import'
import { exportSheet } from '../components/报表归属'
type Source = {
  label?: string
  file?: string
  sheet?: string
  line?: number
  src?: number
}
type Evidence = string[] & {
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
          x.src === first?.src && first?.line ? '第 ' + first.line + ' 行' : '',
        ]
          .filter(Boolean)
          .join(' '),
      )
      .join('、') || '未提供'
  )
}
const states = [
  '全部',
  '有差异',
  '待核实',
  '未执行',
  '不适用',
  '已相符',
  '说明',
]
type Group = {
  item: string
  status: string
  pending: number
  count: number
  rowCount: number
}
type Overview = {
  revision: number
  groups: Group[]
  coverage: string[][]
  pending: number
}
const amounts =
  '余额表借方 余额表贷方 序时账借方 序时账贷方 借方差额 贷方差额'.split(' ')
function OverviewTable({
  data,
  open,
  estimate,
}: {
  data: Overview
  open: (item: string) => void
  estimate: boolean
}) {
  const groups = new Map<string, Group[]>()
  for (const g of data.groups)
    groups.set(g.item, [...(groups.get(g.item) ?? []), g])
  const years = [...new Set(data.coverage.map((r) => r[0]))]
  const types = ['序时账', '月表', '累计表', '辅助明细', '辅助余额', '调整期']
  return (
    <section className="stage">
      <div className="bar">
        <strong>体检总览</strong>待处理 {data.pending} 项（有差异、待核实）
      </div>
      <div className="sheet">
        <table aria-label="资料覆盖">
          <thead>
            <tr>
              <th>年度</th>
              {types.map((k) => (
                <th key={k}>{k}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {years.map((y) => {
              const rows = data.coverage.filter((r) => r[0] === y)
              const only =
                rows.some((r) => r[1] === '序时账') &&
                !rows.some((r) => ['月表', '累计表'].includes(r[1]))
              return (
                <tr key={y}>
                  <td>{y}</td>
                  {types.map((k) => {
                    const labels = rows
                      .filter((r) => r[1] === k)
                      .map((r) =>
                        k === '累计表'
                          ? r[3] +
                            '–' +
                            r[2] +
                            (r[3] === y + '01' && r[2] === y + '12'
                              ? ' 年度累计'
                              : '')
                          : k === '调整期'
                            ? r[2]
                            : r[2].replace(y, '').replace(/^-/, ''),
                      )
                    return (
                      <td key={k} style={{ whiteSpace: 'normal' }}>
                        {only && k === '月表'
                          ? '纯序时账，账表核对未执行，' +
                            (estimate
                              ? '按期初为零推算余额，未与原余额表核对'
                              : '未启用余额推算')
                          : [...new Set(labels)].join('、') || '—'}
                      </td>
                    )
                  })}
                </tr>
              )
            })}
          </tbody>
        </table>
        <div className="band">
          点击检查项目查看明细。累计表按实际覆盖区间核对，缺少月表的月份不作月表核对。
        </div>
        <table aria-label="检查结论">
          <thead>
            <tr>
              {['检查项目', '结论', '待处理事项数', '事项数', '涉及行数'].map(
                (k) => (
                  <th key={k}>{k}</th>
                ),
              )}
            </tr>
          </thead>
          <tbody>
            {[...groups].map(([item, gs]) => (
              <tr key={item} onClick={() => open(item)}>
                <td>
                  <button>{item}</button>
                </td>
                <td>{gs.map((g) => g.status + ' ' + g.count).join(' · ')}</td>
                {(['pending', 'count', 'rowCount'] as const).map((key) => (
                  <td className="num" key={key}>
                    {gs.reduce((n, g) => n + g[key], 0)}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  )
}
const pageSize = 100
type IssuePage = {
  revision: number
  rows: { cells: string[]; [key: string]: unknown }[]
  hasMore: boolean
}
type MemberPage = {
  revision: number
  issueId: number
  members: [number, number | null, number | null, string][]
  nextAfterId: number
  hasMore: boolean
}
const expired = '账套已更新，请刷新体检后重新展开'
function Members({
  issueId,
  revision,
  source,
  refresh,
}: {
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
  if (!data) return <div>{error || '正在读取分录…'}</div>
  return (
    <>
      <div className="bar">
        <button
          disabled={pages.length === 1}
          onClick={() => move(pages.slice(0, -1))}
        >
          上页分录
        </button>
        第 {pages.length} 页
        <button
          disabled={!data.hasMore}
          onClick={() => move([...pages, data.nextAfterId])}
        >
          下页分录
        </button>
      </div>
      <div style={{ overflow: 'auto', maxHeight: '32vh' }}>
        {data.members.map(([id, src, line, raw]) => (
          <div key={id}>
            {raw} · 分录 {id}{' '}
            {src != null && line != null && (
              <button onClick={() => source(String(src), String(line))}>
                来源 {src} 第 {line} 行
              </button>
            )}
          </div>
        ))}
      </div>
    </>
  )
}
export function Checks(p: Props) {
  const [overview, summary] = useState<Overview>()
  const [item, open] = useState('')
  const [rows, set] = useState<Evidence[]>([]),
    [selected, show] = useState<Evidence>(),
    [filter, choose] = useState(0),
    [msg, say] = useState(''),
    [query, find] = useState(''),
    [offset, skip] = useState(0)
  const [more, next] = useState(false)
  const [again, retry] = useState(0)
  const [busy, wait] = useState(false)
  const dialog = useRef<HTMLDialogElement>(null)
  const version = useRef(p.revision)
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
    if (selected) dialog.current?.showModal()
  }, [selected])
  const flow = item === '账表发生核对'
  const cross = item === '辅助跨年衔接'
  const headers = [
    '核对项目',
    '期间',
    '科目编码',
    ...(flow ? amounts : ['账簿金额', '对照金额', '差额']),
    '状态',
    '结果与依据',
    ...(cross ? ['上年辅助对象', '本年辅助对象'] : []),
    '涉及行数',
    '编号',
    '来源',
  ]
  const numeric = (j: number) => j >= 3 && j < (flow ? 9 : 6)
  const cols = (r: Evidence) => [
    r[1],
    r.from && r.to && r.from !== r.to ? r.from + '–' + r.to : r[0],
    r[3],
    ...(flow
      ? r.slice(9, 15)
      : [r.bookAmount ?? '', r.refAmount ?? '', r.delta ?? '']),
    r.status ?? '',
    r[2],
    ...(cross ? [r.prior ?? '', r.current ?? ''] : []),
    String(r.rowCount ?? ''),
    String(r.issueId ?? ''),
    r.bookSource
      ? sources(r.bookSource, r.bookSources) +
        ' / ' +
        sources(r.refSource, r.refSources)
      : r.slice(7, 9).join(' '),
  ]
  async function read(start: number, all: boolean, live: () => boolean) {
    const revision = overview!.revision
    const result: Evidence[] = []
    let at = start
    while (live()) {
      const page = await call<IssuePage>('auditPage', {
        revision,
        auditItem: item,
        auditStatus: filter ? states[filter] : '',
        offset: at,
        limit: all ? 500 : pageSize,
      })
      if (!live() || page.revision !== revision) throw Error(expired)
      for (const { cells, ...meta } of page.rows) {
        const r = Object.assign(cells, meta) as Evidence
        if (!query || cols(r).join(' ').includes(query)) result.push(r)
      }
      if (!all || !page.hasMore || !page.rows.length)
        return { result, hasMore: page.hasMore }
      at += page.rows.length
    }
    throw Error(expired)
  }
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
  }, [p.visible, p.revision, overview, item, filter, query, query ? 0 : offset])
  if (!overview)
    return (
      <div className="band">
        {msg || '正在读取体检总览…'}
        {msg && <button onClick={() => retry(again + 1)}>刷新体检</button>}
      </div>
    )
  if (!item)
    return <OverviewTable data={overview} estimate={!!p.estimate} open={open} />
  const list = (query ? rows.slice(offset, offset + pageSize) : rows).filter(
    (r) => !filter || r.status === states[filter],
  )
  const hasMore = query ? offset + pageSize < rows.length : more
  return (
    <section className="stage">
      <div className="bar">
        <button
          onClick={() => {
            open('')
            set([])
            choose(0)
            find('')
            skip(0)
            say('')
          }}
        >
          返回总览
        </button>
        <strong>{item}</strong>
        {states.map((s, i) => (
          <button
            aria-pressed={filter === i}
            key={s}
            onClick={() => {
              choose(i)
              skip(0)
            }}
          >
            {s}
          </button>
        ))}
        <input
          placeholder="搜索检查结果"
          value={query}
          onChange={(e) => {
            find(e.target.value)
            skip(0)
          }}
        />
        {busy ? '读取中…' : '本页 ' + list.length + ' 项'}
        <div className="spacer" />
        <button
          disabled={busy}
          onClick={() =>
            read(0, true, () => version.current === overview.revision)
              .then(({ result }) =>
                exportSheet(p.tabId, {
                  title: '勾稽体检',
                  headers,
                  rows: result.map(cols),
                  colMeta: headers.map((_, j) => ({
                    role: numeric(j) ? 'amount' : 'text',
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
        双击查看依据和原账。账表发生差额＝余额表－序时账，跨年差额＝本年期初－上年期末。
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
              {headers.map((h) => (
                <th key={h}>{h}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {list.map((r, i) => (
              <tr
                key={i}
                tabIndex={0}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') show(r)
                }}
                onDoubleClick={() => show(r)}
              >
                {cols(r).map((s, j) => (
                  <td
                    key={j}
                    data-diff={
                      j === 5 && r.status === '有差异' ? '' : undefined
                    }
                    title={s}
                    className={
                      (numeric(j) ? 'num ' : '') +
                      (r.status === '有差异' && j === (flow ? 9 : 6)
                        ? 'bad'
                        : '')
                    }
                  >
                    {s}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {(offset > 0 || hasMore) && (
        <div className="bar">
          <button
            disabled={!offset}
            onClick={() => skip(Math.max(0, offset - pageSize))}
          >
            上一页
          </button>
          {offset + 1}
          <button
            disabled={!hasMore || busy}
            onClick={() => skip(offset + list.length)}
          >
            下一页
          </button>
        </div>
      )}
      {selected && (
        <dialog
          className="review-dialog"
          ref={dialog}
          onClose={() => show(undefined)}
        >
          <h3>
            {selected[0]} · {selected[1]} · {selected[3]}
          </h3>
          <p>
            {selected.from ?? selected[0]} 至 {selected.to ?? selected[0]}
            　覆盖至 {selected.cover ?? '未提供'}　已含调整期{' '}
            {selected.included?.join('、') || '无'}　另计调整期{' '}
            {selected.adjustments?.join('、') || '无'}
          </p>
          <div className="compare-check">
            {(['book', 'ref'] as const).map((k) => {
              const source = selected[k === 'book' ? 'bookSource' : 'refSource']
              const dr = selected[k === 'book' ? 'bookDr' : 'refDr'],
                cr = selected[k === 'book' ? 'bookCr' : 'refCr']
              return (
                <article key={k}>
                  <h4>
                    {source?.label ?? (k === 'book' ? '原账' : '核对口径')}
                  </h4>
                  <b className="digits">
                    {selected[k === 'book' ? 'bookAmount' : 'refAmount'] ??
                      '未提供'}{' '}
                    元
                  </b>
                  {(dr != null || cr != null) && (
                    <div>
                      借方 {dr ?? '未提供'}　贷方 {cr ?? '未提供'}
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
          <p>{selected[2]}</p>
          {selected.proof && (
            <p>
              独立上级 {selected.parent}　
              {[
                '期间完整',
                '借贷各自归零',
                '无其他未决差异',
                '上级四项相符',
                '结转明确',
                '余额独立证实',
              ]
                .map(
                  (k, i) => k + ' ' + (selected.proof![i] ? '通过' : '未通过'),
                )
                .join(' · ')}
            </p>
          )}
          {typeof selected.issueId === 'number' &&
            (selected.memberCount ?? 0) > 0 &&
            ['账表发生核对', '红冲归零', '疑似重复'].includes(item) && (
              <details>
                <summary>涉及分录 {selected.memberCount} 行</summary>
                <Members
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
              (['prior', 'current'] as const).map((k) => {
                const aux = selected[k]
                const prior = k === 'prior'
                const month = prior ? selected.from : selected.to
                if (!month || !aux) return null
                return (
                  <div key={k}>
                    {aux}{' '}
                    <button
                      onClick={() => {
                        show(undefined)
                        p.drill({
                          code: selected[3],
                          aux,
                          exactAux: true,
                          from: month,
                          to: month,
                          adjustments: prior ? selected.adjustments : undefined,
                        })
                      }}
                    >
                      {prior ? '上年查明细' : '本年查明细'}
                    </button>
                  </div>
                )
              })
            ) : (
              <button
                onClick={() => {
                  const interval =
                    selected.from !== selected.to ||
                    (flow &&
                      selected.to &&
                      selected.rawPeriod === String(selected.to) &&
                      selected.to % 100 <= 12)
                  show(undefined)
                  p.drill({
                    voucher: selected[4],
                    code: selected[3],
                    ...(interval
                      ? {
                          from: selected.from,
                          to: selected.to,
                          adjustments: selected.adjustments,
                        }
                      : { from: 0, to: 0, rawPeriod: selected.rawPeriod }),
                  })
                }}
              >
                查明细
              </button>
            )}
            <button onClick={() => show(undefined)}>关闭</button>
          </div>
        </dialog>
      )}
    </section>
  )
}
