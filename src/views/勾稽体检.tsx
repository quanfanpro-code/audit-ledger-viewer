import { useEffect, useRef, useState } from 'react'
import type { Props } from '../Stage'
import { readAll, type Info } from '../Workspace'
import { call } from '../Import'
import { Money, exportSheet } from '../components/报表归属'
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
const states = ['全部', '有差额', '待核', '未提供', '已相符']
function state(r: string[]) {
  const s = r[2]
  return s === '相符'
    ? 4
    : /未提供|缺少分月资料/.test(s)
      ? 3
      : /待核|未确定/.test(s)
        ? 2
        : /差额|借差|借贷不平|不等于/.test(s)
          ? 1
          : 2
}
export function Checks(p: Props) {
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
      const tabId = p.tabId
      const info = await call<Info>('query', { tabId, q: { page: '体检' } }),
        list = await readAll(tabId, info)
      if (!live) return
      set(list)
    }
    if (p.visible) load().catch((e) => live && say(String(e)))
    return () => {
      live = false
    }
  }, [p.visible, p.revision])
  useEffect(() => {
    if (selected) dialog.current?.showModal()
  }, [selected])
  const list = rows.filter(
    (r) => (!filter || filter === state(r)) && r.join(' ').includes(query),
  )
  const cols = (r: Evidence) => {
    return [
      r[1],
      r.from && r.to && r.from !== r.to ? r.from + '–' + r.to : r[0],
      r[3],
      r.bookAmount ?? '',
      r.refAmount ?? '',
      state(r) === 4 ? '0' : r[2],
      states[state(r)],
      r.bookSource
        ? sources(r.bookSource, r.bookSources) +
          ' / ' +
          sources(r.refSource, r.refSources)
        : r.slice(7).join(' '),
    ]
  }
  const headers =
    '核对项目 期间 科目编码 账簿金额 对照金额 差额与依据 状态 来源'.split(' ')
  return (
    <section className="stage">
      <div className="bar">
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
                role: [3, 4].includes(j) ? 'amount' : 'text',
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
        借贷平衡按借方与贷方并列，账表发生按借方列示，双击查看两方及贷方发生。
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
                    data-diff={j === 5 && state(r) === 1 ? '' : undefined}
                    title={s}
                    className={
                      j === 3 || j === 4
                        ? 'num'
                        : state(r) === 1 && j >= 5
                          ? 'bad'
                          : ''
                    }
                  >
                    {j === 3 || j === 4 ? s ? <Money v={s} /> : '未提供' : s}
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
                const n = Number(selected[0])
                show(undefined)
                p.drill({
                  voucher: selected[4],
                  code: selected[3],
                  ...(n
                    ? { from: selected.from ?? n, to: selected.to ?? n }
                    : {}),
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
