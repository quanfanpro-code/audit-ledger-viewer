import { 搜索下拉框 } from '../components/搜索下拉框'
import { useAccounts } from '../format'
import { useState, useId } from 'react'
import { Drawer } from '../components/Drawer'
import type { Filter, Info } from '../Workspace'
import type { RecordRow } from '../Grid'
import { decimal4, units4, project } from './科目余额表'

export type Change = (patch: Partial<Filter>, delay?: boolean) => void
export type Account = {
  code: string
  name: string
  level: number
  dims?: string[]
  leaf: boolean
}
export const journalNames: Record<string, string> = {
  account: '会计科目',
  entryMark: '勾选',
  running: '原账逐笔余额',
}
export function journalFields(q: Filter, accounts: Account[]) {
  const single =
    q.page !== '序时账' && accounts.some((a) => a.code === q.code && a.leaf)
  return [
    'entryMark',
    'day',
    'no',
    ...(single
      ? []
      : q.page === '序时账' && !q.splitAccount
        ? ['account']
        : ['code', 'name']),
    'memo',
    ...(q.page === '辅助明细' && q.exactAux && q.aux ? [] : ['dims']),
    'dr',
    'cr',
    ...(q.page === '序时账' ? [] : ['dir', 'running']),
    ...(q.optional ?? []),
  ]
}
export function journalWidths(fields: string[]): Record<string, number> {
  const single = !fields.includes('code') && !fields.includes('account'),
    detail = fields.includes('running')
  if (detail && !single)
    return {
      entryMark: 46,
      day: 98,
      no: 82,
      code: 88,
      name: 184,
      memo: 106,
      dims: 104,
      dr: 124,
      cr: 124,
      dir: 58,
      running: 134,
    }
  return {
    account: 256,
    entryMark: 48,
    day: 102,
    no: 94,
    code: 99,
    name: 184,
    memo: !fields.includes('dims') ? 380 : single ? 228 : 188,
    dims: single ? 167 : 158,
    dr: 128,
    cr: 128,
    dir: 58,
    running: 134,
  }
}
function AmountFilter({
  q,
  update,
  close,
}: {
  q: Filter
  update: Change
  close: () => void
}) {
  const [mode, set] = useState(q.amountMode || 'range')
  const range = mode === 'range' || mode === 'abs'
  return (
    <Drawer title="金额筛选（元）" close={close}>
      <form
        className="remark"
        onSubmit={(e) => {
          e.preventDefault()
          const data = new FormData(e.currentTarget)
          const low = String(data.get('low')),
            high = String(data.get('high') ?? '')
          if (range && low && high && +low > +high) {
            e.currentTarget
              .querySelector<HTMLInputElement>('[name=high]')
              ?.focus()
            return
          }
          update({
            amountMode: mode,
            low,
            high,
            amountTol: String(data.get('tol')),
          })
          close()
        }}
      >
        <搜索下拉框
          aria-label="金额条件"
          value={mode}
          onChange={(e) => set(e.target.value)}
        >
          <option value="exact">精确等于</option>
          <option value="range">区间金额</option>
          <option value="abs">绝对值区间</option>
          <option value="signed_pair">正负同查</option>
        </搜索下拉框>
        <label>
          {range ? '最低金额' : '金额'}
          <input
            type="number"
            step="0.0001"
            name="low"
            required={!range}
            min={mode === 'abs' || mode === 'signed_pair' ? 0 : undefined}
            defaultValue={q.low}
          />
        </label>
        {range && (
          <label>
            最高金额
            <input
              type="number"
              step="0.0001"
              name="high"
              min={mode === 'abs' ? 0 : undefined}
              defaultValue={q.high}
            />
          </label>
        )}
        <label>
          允许误差
          <input
            type="number"
            name="tol"
            min="0"
            step="0.0001"
            defaultValue={q.amountTol || '0'}
          />
        </label>
        <button className="primary">应用</button>
        <button
          type="button"
          onClick={() => {
            update({ amountMode: '', low: '', high: '', amountTol: '' })
            close()
          }}
        >
          清除金额
        </button>
      </form>
    </Drawer>
  )
}
export function JournalTools({
  q,
  update,
  accounts,
  tree,
  toggle,
}: {
  q: Filter
  update: Change
  accounts: Account[]
  tree: boolean
  toggle: () => void
}) {
  const [money, show] = useState(false)
  const account = useAccounts()
  const list = useId()
  const current = account.label(q.code)
  const findCode = (s: string) =>
    accounts.find((a) => a.code === s || account.label(a.code, a.name) === s)
      ?.code
  const index = accounts.findIndex((a) => a.code === q.code)
  const step = (by: number) =>
    update({
      code: accounts[(index + by + accounts.length) % accounts.length].code,
    })
  return (
    <>
      {q.page === '明细' && (
        <button onClick={toggle} aria-pressed={tree}>
          科目树
        </button>
      )}
      {q.page !== '辅助明细' && (
        <>
          {q.page === '明细' && (
            <button disabled={!accounts.length} onClick={() => step(-1)}>
              ‹
            </button>
          )}
          <input
            key={current}
            aria-label="科目速切"
            title={account.path(q.code)}
            list={list}
            defaultValue={current}
            placeholder="科目编码或名称"
            onFocus={(e) => e.target.select()}
            onChange={(e) => {
              const s = e.target.value
              const code = findCode(s)
              // 输入父级编码时，继续等待明细编码。选中下拉项或按回车可直接切换。
              if (
                !s ||
                (code &&
                  (s !== code ||
                    !accounts.some(
                      (a) => a.code !== code && a.code.startsWith(code),
                    )))
              )
                update({ code: code ?? '' })
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
                const s = e.currentTarget.value.trim()
                if (s === current) return
                const prefix = s.split(/\s+/, 1)[0]
                update({
                  code:
                    findCode(s) ??
                    accounts.find((a) => a.code === prefix)?.code ??
                    accounts.find(
                      (a) => s && account.path(a.code, a.name).includes(s),
                    )?.code ??
                    (s === prefix ? s : q.code),
                })
              }
            }}
          />
          <datalist id={list}>
            {accounts.map((a) => (
              <option key={a.code} value={account.label(a.code, a.name)} />
            ))}
          </datalist>
          {q.page === '明细' && (
            <button disabled={!accounts.length} onClick={() => step(1)}>
              ›
            </button>
          )}
        </>
      )}
      <button
        aria-label="金额"
        aria-pressed={!!(q.low || q.high)}
        title={[q.amountMode, q.low, q.high, q.amountTol].join(' ')}
        onClick={() => show(true)}
      >
        金额 ▾
      </button>
      {money && (
        <AmountFilter q={q} update={update} close={() => show(false)} />
      )}
      <button
        aria-pressed={!!q.redOnly}
        onClick={() => update({ redOnly: !q.redOnly })}
      >
        红字
      </button>
      <搜索下拉框
        aria-label="借贷方向"
        value={q.side}
        onChange={(e) => update({ side: e.target.value })}
      >
        <option value="">借 / 贷</option>
        <option>借</option>
        <option>贷</option>
      </搜索下拉框>
      {q.unassigned && (
        <button onClick={() => update({ unassigned: undefined })}>
          {q.unassigned === '原始组合' ? '全部辅助为空' : '未挂' + q.unassigned} ×
        </button>
      )}
      {q.page === '明细' && !q.unassigned && (
        <button
          aria-pressed={!!q.monthly}
          title="按原账顺序分月，显示当前筛选范围的小计"
          onClick={() => update({ monthly: !q.monthly, sort: [] })}
        >
          按月小计
        </button>
      )}
    </>
  )
}
export function AccountTree({
  accounts,
  q,
  update,
}: {
  accounts: Account[]
  q: Filter
  update: Change
}) {
  const account = useAccounts()
  return (
    <div className="account-tree">
      {accounts.map((a) => (
        <button
          key={a.code}
          title={account.path(a.code, a.name)}
          aria-pressed={q.code === a.code}
          style={{ paddingLeft: a.level * 12 }}
          onClick={() => update({ code: a.code })}
        >
          {account.label(a.code, a.name)}
        </button>
      ))}
    </div>
  )
}
// 月结只给原序分录插入展示行，所有金额用原始四位小数累计。
export function monthlyRows(
  data: RecordRow[],
  info: Info,
  fields: string[],
  q: Filter,
) {
  const complete = ![
    q.side,
    q.low,
    q.high,
    q.include,
    q.exclude,
    q.start,
    q.end,
    q.redOnly,
    q.number,
    q.search,
  ].some(Boolean)
  const rows: RecordRow[] = [],
    keys = info.colKeys!
  let month = '',
    dr = 0n,
    cr = 0n,
    yd = 0n,
    yc = 0n
  const get = (i: number, k: string) => data[i][keys.indexOf(k)]
  function summary(label: string, values: Record<string, string>) {
    const row: RecordRow = fields.map((k) =>
      k === 'memo' ? label : (values[k] ?? ''),
    )
    row.rowKind = 'subtotal'
    row.rowId = month + label
    rows.push(row)
  }
  data.forEach((r, i) => {
    if (get(i, 'rawp') !== month) {
      if (month.slice(0, 4) !== get(i, 'rawp').slice(0, 4)) yd = yc = 0n
      month = get(i, 'rawp')
      dr = cr = 0n
      const raw = get(i, 'running')
      if (raw && complete) {
        const opening =
          (get(i, 'dir') === '贷' ? -1n : 1n) * units4(raw) -
          units4(get(i, 'dr')) +
          units4(get(i, 'cr'))
        summary(month + ' 月初余额', {
          dir: opening < 0n ? '贷' : opening > 0n ? '借' : '平',
          running: decimal4(opening < 0n ? -opening : opening),
        })
      }
    }
    rows.push(project(r, keys, fields, i))
    dr += units4(get(i, 'dr'))
    cr += units4(get(i, 'cr'))
    if (i + 1 === data.length || get(i + 1, 'rawp') !== month) {
      yd += dr
      yc += cr
      summary(month + ' 本月合计', { dr: decimal4(dr), cr: decimal4(cr) })
      summary('本年累计（筛选范围）', { dr: decimal4(yd), cr: decimal4(yc) })
      if (get(i, 'running') && complete)
        summary('月末余额', { dir: get(i, 'dir'), running: get(i, 'running') })
    }
  })
  return rows
}
