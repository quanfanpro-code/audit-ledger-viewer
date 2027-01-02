import { 搜索下拉框 } from '../components/搜索下拉框'
import { useAccounts } from '../format'
import { writeTable } from '../ledger'
import { useEffect, useState } from 'react'
import { call } from '../Import'
import type { Report } from '../Stage'
import { Money, exportSheet } from '../components/报表归属'
import { Drawer } from '../components/Drawer'
import { withPeriods } from './财务报表'
type Move = Report['detail'][number]
const id = (r: Move) => JSON.stringify(r.id)
const direction = (r: Move) => (r.dir === 1 ? '借' : '贷')
const group = (r: Move) => [r.source, direction(r), r.item].join(' · ')
function sum(rows: Move[], tax = false) {
  return (
    rows.reduce(
      (s, r) => s + Math.round(10000 * Number(tax ? r.tax : r.amount)),
      0,
    ) / 10000
  )
}
export const Reclass = withPeriods((p) => {
  const account = useAccounts()
  const years = p.years
  const [only, restrict] = useState(false),
    [offset, skip] = useState(0)
  const [year, choose] = useState(p.latest.year),
    [opening, begin] = useState(false),
    [impact, view] = useState(false),
    [hide, fold] = useState(false)
  const [data, set] = useState<Report[]>(),
    [error, warn] = useState(''),
    [filter, focus] = useState(''),
    [selected, mark] = useState<string[]>([])
  const [edit, show] = useState(false),
    [target, aim] = useState(''),
    [amount, amt] = useState(''),
    [tax, vat] = useState(''),
    [include, take] = useState(true),
    [preview, review] = useState(false),
    [busy, wait] = useState(false),
    [message, msg] = useState('')
  const from = year * 100 + 1,
    to = year * 100 + (years.find((y) => y.year === year) ?? p.latest).toMonth
  const point = opening ? from - 1 : to
  function reset() {
    skip(0)
    focus('')
    mark([])
    show(false)
  }
  useEffect(() => {
    let live = true
    reset()
    set(undefined)
    warn('')
    Promise.all(
      [undefined, false, true].map((reclass) =>
        call<Report>('reports', { from, to, readOnly: true, reclass }),
      ),
    )
      .then((x) => live && set(x))
      .catch((e) => live && warn(String(e)))
    return () => {
      live = false
    }
  }, [year, p.revision])
  if (!data || (busy && !edit))
    return (
      <div className="stage">
        <div className="band">{error || '正在读取重分类…'}</div>
      </div>
    )
  const [saved, raw, after] = data
  const rows = after.detail.filter((x) => x.point === point)
  const related = (r: Move, k: string) =>
    impact
      ? r.source === k ||
        r.item === k ||
        (k === '其他流动负债' && !!Number(r.tax))
      : group(r) === k
  const keys = impact
    ? [
        ...new Set(
          rows.flatMap((r) => [
            r.source,
            r.item,
            ...(Number(r.tax) ? ['其他流动负债'] : []),
          ]),
        ),
      ]
    : [...new Set(rows.map(group))]
  const filtered = rows.filter(
      (r) => (!only || r.include) && (!filter || related(r, filter)),
    ),
    batch = filtered.filter((r) => selected.includes(id(r)))
  const value = (r: Report, k: string) =>
    r.balance.find((x) => x[0] === k)?.[1 + r.points.indexOf(point)]
  const change = batch.map((r) => ({
    id: r.id,
    include,
    target: target || r.target,
    amount: amount || r.amount,
    tax: tax || r.tax,
  }))
  const invalid = change.some(
    (v, i) =>
      ![v.amount, v.tax ?? '0'].every((x) => /^\d+(\.\d{1,4})?$/.test(x)) ||
      Math.round((+v.amount + Number(v.tax)) * 10000) >
        Math.round(+batch[i].available * 10000) ||
      (Number(v.tax) &&
        v.target !== '@合同负债' &&
        after.accounts[v.target]?.item !== '合同负债') ||
      (include && batch[i].pending && !amount),
  )
  async function save(enabled: boolean, edits?: typeof change) {
    wait(true)
    warn('')
    try {
      await call('reports', {
        from,
        to,
        version: saved.version,
        baseRev: saved.baseRev,
        reclass: enabled,
        save: true,
        edits,
      })
      // 等待新修订号的数据，避免在旧清单上选户后又被刷新清空。
      set(undefined)
      reset()
    } catch (e) {
      warn(String(e))
    } finally {
      wait(false)
    }
  }
  function output() {
    const headers =
      '时点 编码 客商 科目对 方向 转入项目 状态 转入金额 增值税 原科目'.split(
        ' ',
      )
    const colMeta =
      'period code party group dir target status amount vat source'
        .split(' ')
        .map((role) => ({ role }))
    exportSheet(p.tabId, {
      tableKind: 'reclass',
      title: '重分类明细',
      headers,
      colMeta,
      rows: filtered.map((r) => [
        String(point),
        r.code,
        r.object,
        r.group,
        direction(r),
        r.item,
        r.pending ? '待核' : r.include ? '纳入' : '取消',
        r.amount,
        r.tax ?? '待核',
        r.source,
      ]),
      note: year + '年 · ' + (opening ? '期初' : '期末') + ' · 元',
    })
      .then(msg)
      .catch((e) => warn(String(e)))
  }
  return (
    <section className="stage">
      <div className="bar">
        <label>
          <input
            type="checkbox"
            checked={saved.settings.enabled}
            disabled={busy}
            onChange={(e) => save(e.target.checked)}
          />
          本年度全局应用重分类
        </label>
        <搜索下拉框 value={year} onChange={(e) => choose(+e.target.value)}>
          {years.map((x) => (
            <option key={x.year}>{x.year}</option>
          ))}
        </搜索下拉框>
        {['期末', '期初'].map((s, i) => (
          <button
            key={s}
            aria-pressed={opening === !!i}
            onClick={() => {
              begin(!!i)
              reset()
            }}
          >
            {s}
          </button>
        ))}
        仅调往来原值，不重算坏账准备，不生成分录
        <div className="spacer" />
        <button onClick={() => p.openPage('重分类规则')}>规则配置</button>
        <button onClick={output}>导出 XLSX</button>
      </div>
      <div className="band">
        <button onClick={() => fold(!hide)}>{hide ? '＋' : '−'}</button>
        {['按转入方向汇总', '按报表影响汇总'].map((s, i) => (
          <button
            className={impact === !!i ? 'active' : ''}
            key={s}
            onClick={() => {
              view(!!i)
              reset()
            }}
          >
            {s}
          </button>
        ))}
        {saved.settings.enabled ? '已应用' : '临时预览 · 未应用'} ·{' '}
        {opening ? '年初' : to + ' 期末'} {message}
      </div>
      {error && <div className="fault">{error}</div>}
      {after.warnings
        .filter((w) => w.includes('旧重分类'))
        .map((w) => (
          <div className="fault" key={w}>
            {w}
          </div>
        ))}
      {!hide && (
        <div style={{ maxHeight: '29vh', overflow: 'auto', flexShrink: 0 }}>
          <table>
            <thead>
              <tr>
                {(impact
                  ? '报表项目 调整前 调增 调减 调整后 其中增值税'
                  : '原科目及方向 转入报表项目 户数 已纳入 待核 拟重分类金额 增值税 已纳入金额 待核金额'
                )
                  .split(' ')
                  .map((h) => (
                    <th key={h}>{h}</th>
                  ))}
              </tr>
            </thead>
            <tbody>
              {keys.map((k) => {
                const g = rows.filter((r) => related(r, k)),
                  yes = g.filter((r) => r.include),
                  pending = g.filter((r) => r.pending)
                const a = value(raw, k),
                  b = value(after, k),
                  delta = a && b ? +b - +a : null
                return (
                  <tr
                    key={k}
                    className={filter === k ? 'picked' : ''}
                    onClick={() => {
                      skip(0)
                      focus(filter === k ? '' : k)
                      mark([])
                    }}
                  >
                    {impact ? (
                      <>
                        <td>{k}</td>
                        {[
                          a,
                          delta == null ? null : Math.max(0, delta),
                          delta == null ? null : Math.max(0, -delta),
                          b,
                          k === '其他流动负债' ? sum(yes, true) : '',
                        ].map((v, i) => (
                          <td className="num" key={i}>
                            <Money v={v} />
                          </td>
                        ))}
                      </>
                    ) : (
                      <>
                        <td>
                          {g[0].source} · {direction(g[0])}
                        </td>
                        <td>{g[0].item}</td>
                        {[g.length, yes.length, pending.length].map((n, j) => (
                          <td className="num" key={j}>
                            {n}
                          </td>
                        ))}
                        {[sum(g), sum(g, true), sum(yes), sum(pending)].map(
                          (x, j) => (
                            <td key={j} className="num">
                              <Money v={x} />
                            </td>
                          ),
                        )}
                      </>
                    )}
                  </tr>
                )
              })}
            </tbody>
          </table>
        </div>
      )}
      <div className="band">
        审核底稿 · 共 {filtered.length} 条 · 已纳入{' '}
        {filtered.filter((r) => r.include).length} 条
        <label>
          <input
            type="checkbox"
            checked={only}
            onChange={() => {
              reset()
              restrict(!only)
            }}
          />
          仅纳入
        </label>
        <button
          onClick={() =>
            writeTable([
              [
                '时点',
                '编码',
                '客商',
                '组',
                '方向',
                '转入',
                '状态',
                '金额',
                '税额',
                '来源',
              ],
              ...filtered.map((r) => [
                String(point),
                r.code,
                r.object,
                r.group,
                direction(r),
                r.item,
                r.pending ? '待核' : r.include ? '纳入' : '取消',
                r.amount,
                r.tax ?? '待核',
                r.source,
              ]),
            ])
              .then(() => msg('已复制 ' + filtered.length + ' 行'))
              .catch((e) => warn(String(e)))
          }
        >
          复制筛选结果
        </button>
        <button disabled={!offset} onClick={() => skip(offset - 80)}>
          上一页
        </button>
        <button
          disabled={offset + 80 >= filtered.length}
          onClick={() => skip(offset + 80)}
        >
          下一页
        </button>{' '}
        {filter && <button onClick={reset}>清除筛选 ×</button>}
        <div className="spacer" />
        <button
          disabled={!batch.length}
          onClick={() => {
            aim('')
            amt('')
            vat('')
            take(true)
            review(false)
            show(true)
          }}
        >
          批量修改及预览
        </button>
      </div>
      <div className="sheet">
        <table>
          <thead>
            <tr>
              <th>
                <input
                  type="checkbox"
                  aria-label="跨页全选"
                  checked={!!batch.length && batch.length === filtered.length}
                  onChange={(e) =>
                    mark(e.target.checked ? filtered.map(id) : [])
                  }
                />
              </th>
              {'往来单位 原科目 转入项目 可转余额 拟重分类 增值税 状态 复核'
                .split(' ')
                .map((h) => (
                  <th key={h}>{h}</th>
                ))}
            </tr>
          </thead>
          <tbody>
            {filtered.slice(offset, offset + 80).map((r) => (
              <tr
                key={id(r)}
                data-point={point}
                onDoubleClick={() =>
                  p.drill({
                    from,
                    to: Math.max(from, point),
                    code: r.code,
                    exactCode: true,
                    unassigned: r.unassigned || undefined,
                    aux: r.auxKey,
                    auxKeys: r.auxKeys,
                    auxPeriodKeys: r.auxKeys?.map((key) => [Math.floor(point / 100), key]),
                    exactAux: !!r.auxKey || !!r.auxKeys?.length,
                  })
                }
              >
                <td>
                  <input
                    type="checkbox"
                    checked={selected.includes(id(r))}
                    onChange={(e) =>
                      mark(
                        e.target.checked
                          ? [...selected, id(r)]
                          : selected.filter((k) => k !== id(r)),
                      )
                    }
                  />
                </td>
                <td>{r.object || '未指定'}</td>
                <td>
                  {account.label(
                    r.code,
                    after.names?.[r.code] || account.raw(r.code) || r.source,
                  )}
                </td>
                <td>{r.item}</td>
                {[r.available, r.amount, r.tax].map((v, j) => (
                  <td className="num" key={j}>
                    <Money v={v} />
                  </td>
                ))}
                <td>{r.pending ? '待核' : r.include ? '已纳入' : '取消'}</td>
                <td>{r.manual ? '人工' : '自动'}</td>
              </tr>
            ))}
          </tbody>
        </table>
        {!rows.length && <p>当前时点没有需要重分类的往来余额</p>}
      </div>
      {edit && (
        <Drawer
          title={
            '复核 ' +
            batch.length +
            ' 户 · 覆盖 ' +
            batch.filter((r) => r.manual).length +
            ' 条人工修改'
          }
          close={() => show(false)}
        >
          {preview ? (
            <>
              {change.map((v, i) => (
                <div className="pair" key={i}>
                  <span>
                    {batch[i].object} →{' '}
                    {v.target.startsWith('@')
                      ? v.target.slice(1)
                      : account.label(v.target, after.names?.[v.target])}
                  </span>
                  <Money v={batch[i].include ? batch[i].amount : 0} /> →{' '}
                  <Money v={include ? v.amount : 0} /> 税 <Money v={v.tax} />
                </div>
              ))}
              {!saved.settings.enabled && <p>确认应用将同时启用往来重分类。</p>}
              <button onClick={() => review(false)}>返回修改</button>
              <button disabled={busy} onClick={() => save(true, change)}>
                确认应用
              </button>
            </>
          ) : (
            <>
              <label>
                <input
                  type="checkbox"
                  checked={include}
                  onChange={(e) => take(e.target.checked)}
                />
                纳入调整
              </label>
              <div className="pair">
                转入项目
                <搜索下拉框 value={target} onChange={(e) => aim(e.target.value)}>
                  <option value="">保留原项目</option>
                  {Object.entries(after.catalog)
                    .filter(
                      ([k, r]) =>
                        ['资产', '负债'].includes(r.kind) &&
                        batch.every((m) => m.dir === r.side && m.source !== k),
                    )
                    .map(([k]) => (
                      <option value={'@' + k} key={k}>
                        {k}
                      </option>
                    ))}
                </搜索下拉框>
              </div>
              <div className="pair">
                每户金额
                <input value={amount} onChange={(e) => amt(e.target.value)} />
              </div>
              <div className="pair">
                每户税额
                <input value={tax} onChange={(e) => vat(e.target.value)} />
              </div>
              {invalid && (
                <div className="fault">
                  待核项需明确金额。金额加税额不得超出可转余额，仅合同负债可拆税。
                </div>
              )}
              <button disabled={invalid} onClick={() => review(true)}>
                变更预览
              </button>
            </>
          )}
          {error}
        </Drawer>
      )}
    </section>
  )
})
