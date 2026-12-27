import { useId } from 'react'
import type { Filter, Info } from '../Workspace'
import type { Account, Change } from './序时账与明细'
import { call } from '../Import'
import { displayDims, type Amounts } from './科目余额表'
import type { RecordRow } from '../Grid'
export const auxFields = [
  'code',
  'name',
  'dims',
  'openDir',
  'opening',
  'dr',
  'cr',
  'dir',
  'closing',
]
export const crossFields = [
  'code',
  'name',
  'dims',
  'opening',
  'dr',
  'cr',
  'closingDr',
  'closingCr',
]
export const crossNames = [
  '科目编码',
  '科目名称',
  '辅助项目',
  '期初净余额',
  '借方发生',
  '贷方发生',
  '期末借方余额',
  '期末贷方余额',
]
export const auxWidths = {
  code: 106,
  name: 134,
  dims: 196,
  openDir: 74,
  dir: 74,
  opening: 124,
  dr: 124,
  cr: 124,
  closing: 124,
}
export async function crossSummary(q: Filter, info: Info) {
  const party = q.party?.trim()
  const result = party
    ? await call<{
        rows: (Amounts & { code: string; dims: string })[]
        totalDr: string
        totalCr: string
        complete: boolean
      }>('partyCrossSummary', { party, from: q.from, to: q.to })
    : undefined
  const rows = (result?.rows ?? []).map(
    ({ code, name, dims, opening, dr, cr, closing }, i) => {
      const row: RecordRow = [
        code,
        name,
        displayDims(dims),
        opening ?? '',
        dr ?? '',
        cr ?? '',
        closing == null ? '' : +closing > 0 ? closing : '0',
        closing == null ? '' : +closing < 0 ? closing.slice(1) : '0',
      ]
      row.auxiliary = dims
      row.rowKind = 'cross'
      row.rowId = JSON.stringify([code, dims, i])
      return row
    },
  )
  Object.assign(info, {
    rows,
    count: rows.length,
    colKeys: crossFields,
    cols: crossNames,
    cross: result && { closingDr: result.totalDr, closingCr: result.totalCr },
    note: result?.complete ? '借贷分列' : '部分余额无依据',
  })
}
export function AuxTools({
  q,
  update,
  accounts,
  parties,
}: {
  q: Filter
  update: Change
  accounts: Account[]
  parties: string[]
}) {
  const list = useId()
  return (
    <>
      {['辅助余额', '辅助明细', '按客商跨科目汇总'].map((label, i) => (
        <button
          key={label}
          aria-pressed={q.page === label}
          onClick={() =>
            update({
              page: label,
              sort: [],
              monthly: false,
              level: 99,
              party: q.party || parties[0] || '',
              code: i === 2 ? '' : q.code,
            })
          }
        >
          {label}
        </button>
      ))}
      {q.page === '按客商跨科目汇总' ? (
        <>
          <input
            aria-label="往来单位"
            list={list}
            placeholder="搜索客商并回车"
            defaultValue={q.party}
            onChange={(e) => {
              if (parties.includes(e.target.value))
                update({ party: e.target.value })
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.nativeEvent.isComposing)
                update({ party: e.currentTarget.value })
            }}
          />
          <datalist id={list}>
            {parties.map((x) => (
              <option key={x}>{x}</option>
            ))}
          </datalist>
        </>
      ) : (
        <select
          aria-label="辅助科目"
          className="aux-code"
          value={q.code}
          onChange={(e) =>
            update({ code: e.target.value, aux: '', exactAux: false })
          }
        >
          <option value="">全部科目</option>
          {accounts.map((a) => (
            <option key={a.code} value={a.code}>
              {a.code} {a.name}
            </option>
          ))}
        </select>
      )}
    </>
  )
}
