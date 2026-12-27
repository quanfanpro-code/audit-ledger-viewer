import { useEffect, useRef, useState } from 'react'
import type { Props } from '../Stage'
import { readAll, type Info } from '../Workspace'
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
  members?: string[][]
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
type Overview = { groups: Group[]; coverage: string[][]; pending: number }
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
export function Checks(p: Props) {
  const [overview, summary] = useState<Overview>()
  const [item, open] = useState('')
  const [rows, set] = useState<Evidence[]>([]),
    [selected, show] = useState<Evidence>(),
    [filter, choose] = useState(0),
    [msg, say] = useState(''),
    [query, find] = useState(''),
    [offset, skip] = useState(0)
  const dialog = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    let live = true
    async function load() {
      if (!item) {
        const data = await call<Overview>('auditOverview')
        if (live) summary(data)
        return
      }
      const tabId = p.tabId
      const info = await call<Info>('query', {
          tabId,
          q: { page: '体检', auditItem: item },
        }),
        list = await readAll(tabId, info)
      if (!live) return
      set(list)
    }
    if (p.visible) load().catch((e) => live && say(String(e)))
    return () => {
      live = false
    }
  }, [p.visible, p.revision, item])
  useEffect(() => {
    if (selected) dialog.current?.showModal()
  }, [selected])
  if (!item)
    return overview ? (
      <OverviewTable data={overview} estimate={!!p.estimate} open={open} />
    ) : (
      <div className="band">{msg || '正在读取体检总览…'}</div>
    )
  const flow = item === '账表发生核对'
  const headers = [
    '核对项目',
    '期间',
    '科目编码',
    ...(flow ? amounts : ['账簿金额', '对照金额', '差额']),
    '状态',
    '结果与依据',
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
    String(r.rowCount ?? ''),
    String(r.issueId ?? ''),
    r.bookSource
      ? sources(r.bookSource, r.bookSources) +
        ' / ' +
        sources(r.refSource, r.refSources)
      : r.slice(7, 9).join(' '),
  ]
  const list = rows.filter(
    (r) =>
      (!filter || r.status === states[filter]) &&
      (!query || cols(r).join(' ').includes(query)),
  )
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
        {list.length} 项<div className="spacer" />
        <button
          onClick={() =>
            exportSheet(p.tabId, {
              title: '勾稽体检',
              headers,
              rows: list.map(cols),
              colMeta: headers.map((_, j) => ({
                role: numeric(j) ? 'amount' : 'text',
              })),
            })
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
            {list.slice(offset, offset + 200).map((r, i) => (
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
      {list.length > 200 && (
        <div className="bar">
          <button disabled={!offset} onClick={() => skip(offset - 200)}>
            上一页
          </button>
          {offset + 1}
          <button
            disabled={offset + 200 >= list.length}
            onClick={() => skip(offset + 200)}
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
          {!!selected.members?.length && (
            <details>
              <summary>涉及分录 {selected.members.length} 行</summary>
              {selected.members.map((m) => (
                <p key={m[0]}>
                  {m[3]} · 分录 {m[0]}{' '}
                  <button onClick={() => p.source(String(m[1]), String(m[2]))}>
                    来源 {m[1]} 第 {m[2]} 行
                  </button>
                </p>
              ))}
            </details>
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
            <button onClick={() => show(undefined)}>关闭</button>
          </div>
        </dialog>
      )}
    </section>
  )
}
