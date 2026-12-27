import { call } from '../Import'
import type { Filter, Info } from '../Workspace'
import type { RecordRow, Total } from '../Grid'
import { amount } from '../format'
import { useDisplay } from '../偏好'
import './账簿.css'

export type Totals = {
  openingDr: string
  openingCr: string
  dr: string
  cr: string
  closingDr: string
  closingCr: string
  complete: boolean
  balanced: boolean | null
}
export type Amounts = {
  name: string
  opening: string | null
  closing: string | null
  dr: string | null
  cr: string | null
}
type Children = {
  rows: Amounts[]
  dimBy: string
  unassigned: Amounts & { pending: boolean }
  diff: Amounts
  missingBalanceReason: string
  dims: string[]
}
export const balanceFields = (q: Filter) => [
  'code',
  'name',
  ...(q.net ? [] : ['openDir']),
  'opening',
  'dr',
  'cr',
  ...(q.net ? [] : ['dir']),
  'closing',
  ...(q.quantity ? ['qty', 'unit'] : []),
]
export const balanceNames: Record<string, string> = { dir: '期末方向' }
export const balanceWidths = {
  code: 114,
  name: 274,
  openDir: 76,
  dir: 76,
  opening: 134,
  dr: 134,
  cr: 134,
  closing: 134,
}
// 只消除已由同一维度“编码 名称”完整表达的重复片段。原始键仍用于联查。
export function displayDims(raw: string) {
  const parts = raw
    .replace(/(^|；|【辅助信息不一致，(?:主账|辅助账) )(?:原文)?未拆分:/g, '$1')
    .split('；')
  const duplicate = new Set<string>()
  for (const part of parts) {
    const match = /^[^:]+:([^ ]+) (.+)$/.exec(part)
    if (match && parts.includes(match[1]) && parts.includes(match[2])) {
      duplicate.add(match[1])
      duplicate.add(match[2])
    }
  }
  return parts.filter((s) => !duplicate.has(s)).join('；')
}
export function project(
  r: RecordRow,
  keys: string[],
  fields: string[],
  index: number,
): RecordRow {
  return Object.assign(
    fields.map((k) =>
      k === 'dims' ? displayDims(r[keys.indexOf(k)]) : r[keys.indexOf(k)],
    ),
    {
      raw: r,
      index,
      rowId: r.rowId,
      rowKind: r.rowKind,
      tag: r.tag,
      note: r.note,
      voucherKey: r.voucherKey,
      markKey: r.markKey,
      sourceId: r.sourceId,
    },
  )
}
export function units4(s: string) {
  const [a, b = ''] = s.replace('-', '').split('.')
  return (
    BigInt((a || '0') + b.padEnd(4, '0').slice(0, 4)) *
    (s.startsWith('-') ? -1n : 1n)
  )
}
export function decimal4(n: bigint) {
  const s = String(n < 0n ? -n : n).padStart(5, '0')
  return (n < 0n ? '-' : '') + s.slice(0, -4) + '.' + s.slice(-4)
}
export async function balanceRows(
  q: Filter,
  keys: string[],
  data: RecordRow[],
) {
  const fields = balanceFields(q),
    rows: RecordRow[] = []
  const children = new Map<string, Children>()
  for (const [i, r] of data.entries()) {
    const get = (k: string) => r[keys.indexOf(k)]
    const code = get('code')
    const row = project(r, keys, fields, i)
    row.rowKind = get('level') === '1' ? 'root' : 'balance'
    if (q.net)
      for (const [k, d] of [
        ['opening', 'openDir'],
        ['closing', 'dir'],
      ])
        if (get(d) === '贷' && get(k)) row[fields.indexOf(k)] = '-' + get(k)
    rows.push(row)
    if (!r.hasAux || r.hasChildren || !(code in q.auxOpen)) continue
    const group = await call<Children>('balanceAuxChildren', {
      code,
      from: q.from,
      to: q.to,
      dimBy: q.auxOpen[code],
    })
    children.set(code, group)
    const { unassigned, diff, missingBalanceReason: reason } = group
    function add(item: Amounts, kind: string) {
      const vals: Record<string, string> = {
        code: '',
        name: group.dimBy === '原始组合' ? displayDims(item.name) : item.name,
        dr: item.dr ?? '',
        cr: item.cr ?? '',
      }
      for (const [key, d] of [
        ['opening', 'openDir'],
        ['closing', 'dir'],
      ] as const) {
        const v = item[key]
        vals[d] = v == null ? '' : +v < 0 ? '贷' : +v > 0 ? '借' : '平'
        vals[key] = v == null ? '' : q.net ? v : v.replace(/^-/, '')
      }
      const child: RecordRow = fields.map((k) => vals[k] ?? '')
      child.raw = r
      child.rowKind = kind
      child.rowId = JSON.stringify([code, group.dimBy, kind, item.name])
      if (kind === 'aux')
        child.auxiliary =
          group.dimBy === '原始组合' ? item.name : group.dimBy + ':' + item.name
      child.note =
        kind === 'gap'
          ? '与科目金额的差异，仅作核对，不计合计'
          : item.opening == null || item.closing == null
            ? reason
            : ''
      rows.push(child)
    }
    group.rows.forEach((x) => add(x, 'aux'))
    if (
      unassigned.pending ||
      [
        unassigned.opening,
        unassigned.dr,
        unassigned.cr,
        unassigned.closing,
      ].some(Number)
    )
      add(unassigned, 'unassigned')
    if (unassigned.pending) add(diff, 'gap')
  }
  return { rows, children }
}
type Change = (patch: Partial<Filter>, delay?: boolean) => void
export function BalanceTools({
  q,
  update,
  locate,
}: {
  q: Filter
  update: Change
  locate: (s: string) => void
}) {
  const levels = Array.from({ length: 9 }, (_, i) => i + 1)
  const reset = {
    expand: [],
    auxOpen: {},
    levelMode: 'upto' as const,
    custom: false,
  }
  return (
    <>
      <select
        aria-label="科目级次"
        value={
          q.custom
            ? 'custom'
            : q.levelMode === 'leaf'
              ? 'leaf'
              : (q.levelMode === 'exact' ? 'exact' : '') + q.level
        }
        onChange={(e) => {
          const v = e.target.value
          if (v === 'custom') return update({ custom: true })
          update({
            ...reset,
            levelMode:
              v === 'leaf' ? 'leaf' : v.startsWith('exact') ? 'exact' : 'upto',
            level: parseInt(v.replace('exact', '')) || 1,
          })
        }}
      >
        {levels.map((n) => (
          <option key={n} value={n}>
            {n === 1 ? '显示到一级' : '显示到 ' + n + ' 级'}
          </option>
        ))}
        <option value="99">全部展开</option>
        <option value="reset">全部收缩</option>
        <option value="leaf">只看末级</option>
        <optgroup label="只看指定级次">
          {levels.map((n) => (
            <option key={n} value={'exact' + n}>
              只看第 {n} 级
            </option>
          ))}
        </optgroup>
        <option value="custom">自定义展开</option>
      </select>
      <select
        aria-label="定位大类"
        value=""
        onChange={(e) => locate(e.target.value)}
      >
        <option value="">定位大类</option>
        {['资产', '负债', '权益', '成本', '损益'].map((x, i) => (
          <option key={x} value={[1, 2, 4, 5, 6][i]}>
            {x}
          </option>
        ))}
      </select>
      <label title="隐藏期初、发生、期末全为零的科目">
        <input
          type="checkbox"
          checked={q.hideAllZero}
          onChange={(e) => update({ hideAllZero: e.target.checked })}
        />
        隐藏全零科目
      </label>
      <button onClick={() => update({ net: !q.net })}>
        {q.net ? '借正贷负' : '方向 + 余额'}
      </button>
      <button onClick={() => update({ full: !q.full })}>
        {q.full ? '全称' : '简称'}
      </button>
    </>
  )
}
export function accountCell(
  q: Filter,
  info: Info,
  r: RecordRow,
  k: string,
  change: Change,
) {
  if (k !== 'name' || !r.raw) return
  const code = r.raw[info.colKeys!.indexOf('code')],
    name = r[1],
    group = info.children?.get(code)
  if (r.index == null)
    return (
      <span className="branch" title={r.note}>
        {name} {r.note && <small>{r.note}</small>}
      </span>
    )
  const { hasChildren, hasAux, carryDiff } = r.raw
  const level = +r.raw[info.colKeys!.indexOf('level')]
  const open = hasChildren
    ? q.levelMode === 'upto' && (level < q.level || q.expand.includes(code))
    : !!group
  function toggle() {
    if (!hasChildren) {
      const auxOpen = { ...q.auxOpen }
      if (open) delete auxOpen[code]
      else auxOpen[code] = ''
      return change({ auxOpen, custom: true })
    }
    const expanded = new Set(q.expand)
    for (const item of info.rows ?? []) {
      if (item.index == null) continue
      const key = item[0]
      if (
        (code.startsWith(key) && key !== code) ||
        (q.levelMode === 'upto' &&
          +item.raw![info.colKeys!.indexOf('level')] < q.level)
      )
        expanded.add(key)
    }
    if (open) expanded.delete(code)
    else expanded.add(code)
    change({
      custom: true,
      level: 1,
      levelMode: 'upto',
      expand: [...expanded],
      search: '',
      code: '',
    })
  }
  return (
    <span
      style={{ paddingLeft: (q.levelMode === 'upto' ? level - 1 : 0) * 14 }}
      title={name + ' · ' + r.raw[info.colKeys!.indexOf('source')]}
    >
      {hasChildren || hasAux ? (
        <button
          className="branch-toggle"
          aria-label={(open ? '收起 ' : '展开 ') + code}
          onClick={toggle}
        >
          {open ? '−' : '+'}
        </button>
      ) : (
        <i className="branch-space" />
      )}
      {name} {hasAux && !hasChildren && <small>辅</small>}
      {group && group.dims.length > 1 && (
        <select
          aria-label="辅助维度"
          value={group.dimBy}
          onChange={(e) =>
            change({ auxOpen: { ...q.auxOpen, [code]: e.target.value } })
          }
        >
          {[...new Set([...group.dims, '原始组合'])].map((d) => (
            <option key={d} value={d}>
              按{d}查看
            </option>
          ))}
        </select>
      )}
      {carryDiff && (
        <strong className="negative" title="本年期初减上年期末">
          {' '}
          衔接差异 {amount(carryDiff).text} 元
        </strong>
      )}
    </span>
  )
}
export function balanceTotals(
  info: Info,
  q: Filter,
  prefs: ReturnType<typeof useDisplay>,
  stat?: Record<string, number>,
): Total[] {
  function total(t: Totals, full: boolean) {
    const values: Total['values'] = { dr: t.dr, cr: t.cr }
    const tip = ['期初借方', '期初贷方', '期末借方', '期末贷方']
      .map(
        (s, i) =>
          s +
          ' ' +
          amount([t.openingDr, t.openingCr, t.closingDr, t.closingCr][i], prefs)
            .text,
      )
      .join('　')
    for (const [k, d, a, b] of [
      ['opening', 'openDir', t.openingDr, t.openingCr],
      ['closing', 'dir', t.closingDr, t.closingCr],
    ]) {
      const net = units4(a) - units4(b)
      if (t.complete) {
        values[k] = decimal4(!q.net && net < 0n ? -net : net)
        values[d] = net < 0n ? '贷' : net > 0n ? '借' : '平'
      }
    }
    const status = !t.complete
      ? '资料不全'
      : t.balanced
        ? '借贷平衡'
        : '存在差额'
    return {
      label: (
        <span title={tip}>
          {full ? (
            <>
              {'全账套合计　'}
              <b
                className={
                  !t.complete ? '' : t.balanced ? 'balanced' : 'negative'
                }
              >
                ● {status}
              </b>{' '}
              · {prefs.金额单位}
            </>
          ) : (
            <>
              当前筛选合计{' '}
              {stat && (
                <small>
                  选区 {stat.count}　合计 {amount(stat.sum, prefs).text}　平均{' '}
                  {amount(stat.avg, prefs).text}
                </small>
              )}
            </>
          )}
        </span>
      ),
      values,
    }
  }
  return [total(info.fullTotals!, true), total(info.filteredTotals!, false)]
}
