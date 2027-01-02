import { useAccounts } from '../format'
import { useEffect, useState } from 'react'
import type { Filter, Info } from '../Workspace'
import type { Account, Change } from './序时账与明细'
import { call } from '../Import'
import { 搜索下拉框 } from '../components/搜索下拉框'

import type { RecordRow } from '../Grid'
export const crossFields = [
  'code',
  'name',
  'dims',
  'openingDr',
  'openingCr',
  'dr',
  'cr',
  'closingDr',
  'closingCr',
]
export const crossNames = [
  '科目编码',
  '科目名称',
  '辅助项目',
  '期初借方余额',
  '期初贷方余额',
  '借方发生',
  '贷方发生',
  '期末借方余额',
  '期末贷方余额',
]
export const auxWidths = {
  code: 106,
  name: 190,
  dims: 196,
  openDir: 74,
  dir: 74,
  opening: 124,
  dr: 124,
  cr: 124,
  closing: 124,
}

type Pair = [string, string]
// 与入库编码一致，先按原始分项拆开，最后再还原专栏值。
export function dimParts(raw: string) {
  return raw.split('；')
}
export function dimText(raw: string) {
  return raw.replaceAll('\uE0002', '').replaceAll('\uE0001', '；').replaceAll('\uE0000', '\uE000')
}
export function auxLink(raw: string, existing: Pair[] = []) {
  const parts = dimParts(raw.split(' 【辅助信息不一致')[0])
  const pairs = parts.flatMap<Pair>((s) => {
    const pos = s.indexOf(':')
    return pos > 0 && pos < s.length - 1 && !/^(原文)?未拆分:/.test(s)
      ? [[s.slice(0, pos), dimText(s.slice(pos + 1))]]
      : []
  })
  if (!pairs.length || new Set(pairs.map((p) => p[0])).size !== pairs.length)
    return { aux: raw, exactAux: !!raw, dimFilters: existing }
  return {
    aux: '',
    exactAux: false,
    dimFilters: Array.from(
      new Map([...existing.filter(([key]) => key !== '@party'), ...pairs]),
    ),
  }
}
export async function crossSummary(q: Filter, epoch: number): Promise<Info> {
  const result = await call<{
    rows: Record<string, string>[]
    totals: Record<string, string>
    complete: boolean
    flowComplete: boolean
  }>('partyCrossSummary', { q })
  const rows = result.rows.map((x) => {
    const row: RecordRow = crossFields.map((k) => x[k] ?? '')
    row.rowKind = 'cross'
    row.rowId = x.code
    return row
  })
  return {
    rows,
    count: rows.length,
    colKeys: crossFields,
    cols: crossNames,
    cross: result.totals,
    epoch,
    lines: false,
    open: null,
    debit: 0,
    credit: 0,
    note:
      (result.complete ? '余额合计' : '已知余额合计 · 部分借贷余额缺少依据') +
      (result.flowComplete === false ? ' · 发生额资料不全' : ''),
  }
}
type Directory = { items: string[]; total: number; dims: string[] }
export function AuxTools({
  q,
  update,
  accounts,
  revision,
}: {
  q: Filter
  update: Change
  accounts: Account[]
  revision: number
}) {
  const cross = q.page === '跨科目汇总'
  const [active, select] = useState('')
  const dim = cross ? q.crossDim || '@party' : active
  const account = useAccounts()
  const [keyword, search] = useState('')
  const [loadedKeyword, setLoadedKeyword] = useState('')
  const [cursor, move] = useState({ scope: '', offset: 0 })
  const [data, show] = useState<Directory>({ dims: [], items: [], total: 0 })
  const [error, warn] = useState('')
  const filters = q.dimFilters ?? []
  const others = filters.filter(([k]) => k !== dim)
  const current = filters.find(([k]) => k === dim)?.[1] ?? ''
  const scope = JSON.stringify([
    revision,
    q.page,
    q.from,
    q.to,
    q.rawPeriod,
    q.balanceMode,
    q.balanceRangeKey,
    q.auxSource,
    q.adjustments,
    q.code,
    q.exactCode,
    q.aux,
    q.auxKeys,
    q.auxPeriodKeys,
    q.businessOnly,
    q.exactAux,
    others,
    dim,
    keyword,
  ])
  const offset = cursor.scope === scope ? cursor.offset : 0
  const more = (offset: number) => move({ scope, offset })
  useEffect(() => {
    if (cursor.scope !== scope) more(0)
    let live = true
    warn('')
    if (!offset) show((old) => ({ ...old, items: [], total: 0 }))
    void call<Directory>('auxDirectory', {
      q: { ...q, dimFilters: others },
      dim,
      keyword,
      offset,
    })
      .then((result) => {
        if (live) {
          setLoadedKeyword(keyword)
          show((old) =>
            offset
              ? { ...result, items: [...old.items, ...result.items] }
              : result,
          )
        }
      })
      .catch((e) => {
        if (live) {
          setLoadedKeyword(keyword)
          warn(String(e))
        }
      })
    return () => {
      live = false
    }
  }, [scope, offset])
  function reset() {
    search('')
    more(0)
  }
  function label(k: string) {
    if (k === '@party') return '客商'
    if (/#\d+$/.test(k)) return k.replace(/#(\d+)$/, '（第$1列）')
    return data.dims.some((x) => x.startsWith(k + '#')) ? k + '（第1列）' : k
  }
  function choose(key: string, value: string) {
    const pairs = new Map(filters)
    if (key) pairs.set(key, value)
    update({ dimFilters: [...pairs], ...(cross ? { crossDim: key } : {}) })
  }
  function keyLabel(key: string) {
    return dimParts(key)
      .map((part) => {
        const i = part.indexOf(':')
        return i < 0
          ? dimText(part)
          : label(part.slice(0, i)) + ':' + dimText(part.slice(i + 1))
      })
      .join('；')
  }
  return (
    <>
      {['辅助余额', '辅助明细', '跨科目汇总'].map((page) => (
        <button
          key={page}
          aria-pressed={q.page === page}
          onClick={() => {
            reset()
            select('')
            update({ page, sort: [], sortKeys: [], monthly: false, level: 99 })
          }}
        >
          {page}
        </button>
      ))}
      {!cross && (
        <搜索下拉框
          aria-label="辅助科目"
          className="aux-code"
          value={q.code}
          onChange={(e) => {
            reset()
            update({ code: e.target.value, exactCode: false })
          }}
        >
          <option value="">全部科目</option>
          {accounts.map((a) => (
            <option key={a.code} value={a.code}>
              {account.label(a.code, a.name)}
            </option>
          ))}
        </搜索下拉框>
      )}
      <搜索下拉框
        aria-label="辅助维度"
        value={dim}
        onChange={(e) => {
          const key = e.target.value
          select(key)
          reset()
          if (key) choose(key, filters.find(([k]) => k === key)?.[1] ?? '')
        }}
      >
        {cross ? (
          <option value="@party">客商</option>
        ) : (
          <option value="">添加维度</option>
        )}
        {[...new Set([...data.dims, ...filters.map(([k]) => k), dim])]
          .filter((k) => k && k !== '@party')
          .map((k) => (
            <option value={k} key={k}>
              {label(k)}
            </option>
          ))}
      </搜索下拉框>
      {dim && (
        <>
          <搜索下拉框
            aria-label="辅助具体项"
            value={current}
            onChange={(e) => choose(dim, e.target.value)}
            localFilter={false}
            remotePending={keyword !== loadedKeyword}
            onSearch={(text) => {
              more(0)
              search(text)
            }}
            footer={
              data.total > data.items.length ? (
                <button type="button" onClick={() => more(data.items.length)}>
                  继续加载
                </button>
              ) : undefined
            }
          >
            <option value="" hidden={keyword.trim() !== ''}>
              全部{label(dim)}（{data.total}）
            </option>
            {[...new Set(
              keyword.trim()
                ? [
                    ...data.items,
                    ...(current && !data.items.includes(current) ? [current] : []),
                  ]
                : [current, ...data.items],
            )]
              .filter(Boolean)
              .map((x) => (
                <option
                  key={x}
                  value={x}
                  hidden={
                    keyword.trim() !== '' &&
                    x === current &&
                    !data.items.includes(x)
                  }
                >
                  {x}
                </option>
              ))}
          </搜索下拉框>
        </>
      )}
      {filters.map(([k, v]) => (
        <button
          key={k}
          onClick={() => {
            if (k === dim) {
              select('')
              reset()
            }
            update({
              dimFilters: filters.filter(([x]) => k !== x),
              ...(cross && k === dim ? { crossDim: '@party' } : {}),
            })
          }}
        >
          {label(k)}
          {v ? '：' + v : ''} ×
        </button>
      ))}
      {!!(q.aux || q.auxPeriodKeys?.length) && (
        <button onClick={() => update({ aux: '', exactAux: false })}>
          {q.exactAux ? '精确' : '搜索'}{' '}
          {q.businessOnly && '已排除确认结转 '}
          {q.auxPeriodKeys?.length
            ? q.auxPeriodKeys
                .map(([p, key]) => {
                  const period = p < 10000 ? p + '年' : Math.floor(p / 100) + '年第' + (p % 100) + '期'
                  return period + ' ' + (keyLabel(key) || '未指定')
                })
                .join('、')
            : q.exactAux
              ? (q.auxKeys?.length ? q.auxKeys : [q.aux]).map(keyLabel).join('、')
              : q.aux}{' '}
          ×
        </button>
      )}
      {!!(filters.length || q.aux) && (
        <button
          onClick={() => {
            select('')
            reset()
            update({
              dimFilters: [],
              aux: '',
              exactAux: false,
              crossDim: undefined,
            })
          }}
        >
          重置辅助条件
        </button>
      )}
      {error && <span role="alert">{error}</span>}
    </>
  )
}
