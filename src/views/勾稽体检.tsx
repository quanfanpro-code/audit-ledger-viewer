import { useEffect, useRef, useState } from 'react'
import type { Props } from '../Stage'
import { readAll, type Info } from '../Workspace'
import { call } from '../Import'
import { Money, exportSheet } from '../components/报表归属'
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
  const [rows, set] = useState<string[][]>([]),
    [selected, show] = useState<string[]>(),
    [filter, choose] = useState(0),
    [msg, say] = useState(''),
    [query, find] = useState(''),
    [offset, skip] = useState(0)
  const dialog = useRef<HTMLDialogElement>(null)
  const [values, amounts] = useState<Record<string, string[]>>({})
  useEffect(() => {
    let live = true
    async function load() {
      const tabId = p.tabId
      const info = await call<Info>('query', { tabId, q: { page: '体检' } }),
        list = await readAll(tabId, info)
      if (!live) return
      set(list)
      const by: Record<string, string[]> = {}
      for (const r of list) {
        if (!live) return
        const [raw, item, res, code] = r,
          n = +raw
        if (!/^\d{6}$/.test(raw) || n % 100 > 12 || state(r) === 3) continue
        if (!['序时账全表', '凭证借贷', '账表发生核对'].includes(item)) continue
        const key = r.join('|')
        const delta = res.match(/借差 ([-.\d]+) 贷差 ([-.\d]+)/)
        if (item === '账表发生核对' && !delta) continue
        const t = await call<Info>('query', {
          tabId: tabId + '-check',
          q: {
            page: r[4] ? '凭证' : '序时账',
            voucher: r[4],
            from: n,
            to: n,
            code: delta ? code : '',
            exactCode: true,
          },
        })
        if (delta)
          by[key] = [
            String(t.debit),
            String(t.debit + +delta[1]),
            String(t.credit),
            String(t.credit + +delta[2]),
          ]
        else if (
          Math.abs(
            t.debit - t.credit - Number(res.match(/-?\d+\.\d+/)?.[0] ?? 0),
          ) < 0.00005
        )
          by[key] = [String(t.debit), String(t.credit)]
        if (live) amounts({ ...by })
      }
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
  const cols = (r: string[]) => {
    const v = values[r.join('|')]
    return [
      r[1],
      r[0],
      r[3],
      v?.[0] ?? '',
      v?.[1] ?? '',
      state(r) === 4 ? '0' : r[2],
      states[state(r)],
      r[7] + ' ' + r[8] + ' ' + r[6],
    ]
  }
  const headers =
    '核对项目 期间 科目编码 账簿金额 对照金额 差额与依据 状态 来源'.split(' ')
  const v = selected && values[selected.join('|')]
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
          <div className="compare-check">
            {['原账', '核对口径'].map((s, i) => (
              <article key={i}>
                <h4>{s}</h4>
                {v?.length === 4 ? '借方' : i ? '贷方' : '借方'}　
                <Money v={v?.[i]} />
                {v?.length === 4 && (
                  <div>
                    贷方　
                    <Money v={v[i + 2]} />
                  </div>
                )}
                <div>{i ? selected[2] : selected.slice(7).join(' ')}</div>
              </article>
            ))}
          </div>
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
                  ...(n ? { from: n, to: n } : {}),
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
