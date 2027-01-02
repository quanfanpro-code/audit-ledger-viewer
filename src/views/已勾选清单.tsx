import { 搜索下拉框 } from '../components/搜索下拉框'
import { useAccounts } from '../format'
import { useState, useEffect, useRef } from 'react'
import { readPage, readAll, type Info } from '../Workspace'
import { call } from '../Import'
import { exportSheet, Money } from '../components/报表归属'
import type { Props } from '../Stage'
import type { RecordRow } from '../Grid'
import { writeTable } from '../ledger'
const tags = [
  '',
  '抽凭',
  '疑点',
  '函证',
  '已核',
  '待查合同',
  '待核实',
  '疑似异常',
  '已核对',
]
export function AuditTag({
  value = '',
  change,
}: {
  value?: string
  change: (v: string) => void
}) {
  return (
    <搜索下拉框
      aria-label="审计标签"
      value={value}
      onChange={(e) => change(e.target.value)}
    >
      {[...new Set([...tags, value])].map((t) => (
        <option key={t} value={t}>
          {t || '未标记'}
        </option>
      ))}
    </搜索下拉框>
  )
}
type Pending = {
  id: number
  kind: string
  originalKey: string
  summary: string
  reason: string
  tag: string
  note: string
}
function PendingRow({
  item,
  tabId,
  say,
}: {
  item: Pending
  tabId: string
  say: (s: string) => void
}) {
  const account = useAccounts()
  const [number, find] = useState(''),
    [choices, list] = useState<Map<string, string>>(new Map()),
    [key, pick] = useState('')
  const [offset, skip] = useState(0),
    [count, total] = useState(0)
  const voucher = item.kind === '凭证'
  async function search(index: number) {
    try {
      const id = tabId + '-pending'
      const info = await call<Info>('query', {
        tabId: id,
        q: { page: '序时账', number: number.trim() },
      })
      const rows =
        index < info.count ? await readPage(id, info.epoch, index) : []
      const next = new Map<string, string>()
      for (const r of rows) {
        const target = voucher ? r.voucherKey : r.markKey
        if (target && !next.has(target))
          next.set(
            target,
            [
              r[0],
              r[1],
              account.label(r[2], r[3]),
              r[4],
              r[6],
              r[7],
              '来源行 ' + r[19],
            ].join(' '),
          )
      }
      skip(index)
      total(info.count)
      list(next)
      pick('')
      say(next.size ? '' : '未查到对应分录')
    } catch (e) {
      say(String(e))
    }
  }
  return (
    <div>
      <p>
        {item.kind} · {item.originalKey} · {item.reason}　标签{' '}
        {item.tag || '未提供'}　备注 {item.note || '未提供'}
      </p>
      <details>
        <summary>原始记录</summary>
        {item.summary}
      </details>
      <div className="bar">
        <input
          aria-label="查找目标凭证"
          placeholder="凭证字号"
          value={number}
          onChange={(e) => {
            find(e.target.value)
            pick('')
            list(new Map())
            total(0)
          }}
        />
        <button onClick={() => search(0)}>查找分录</button>
        {count > 512 && (
          <>
            <button disabled={!offset} onClick={() => search(offset - 512)}>
              上一页
            </button>
            <button
              disabled={offset + 512 >= count}
              onClick={() => search(offset + 512)}
            >
              下一页
            </button>
          </>
        )}
        <搜索下拉框
          aria-label="关联目标"
          value={key}
          onChange={(e) => pick(e.target.value)}
        >
          <option value="">选择新{item.kind}</option>
          {[...choices].map(([k, label]) => (
            <option key={k} value={k}>
              {label}
            </option>
          ))}
        </搜索下拉框>
        <button
          disabled={!key}
          onClick={() =>
            call('restorePending', { id: item.id, key })
              .then(() => say('已恢复勾选、标签及备注'))
              .catch((e) => say(String(e)))
          }
        >
          确认恢复
        </button>
      </div>
    </div>
  )
}
export function Marked(p: Props) {
  const account = useAccounts()
  const [whole, choose] = useState(p.initialTab === '凭证清单'),
    [direct, only] = useState(false),
    [version, refresh] = useState(0),
    [msg, say] = useState(''),
    [offset, skip] = useState(0)
  const [data, set] = useState<{
    entries: RecordRow[]
    vouchers: RecordRow[]
    pending: Pending[]
    counts: Map<string, number>
    epochs: number[]
  }>()
  const ticket = useRef(0)
  useEffect(() => {
    if (!p.visible) return
    const id = ++ticket.current
    skip(0)
    set(undefined)
    async function load() {
      const [entries, vouchers] = await Promise.all(
        ['分录清单', '凭证清单'].map(async (page, i) => {
          const tabId = p.tabId + '-' + i,
            info = await call<Info>('query', {
              tabId,
              q: { page, includeWhole: i === 0 },
            })
          return { rows: await readAll(tabId, info), epoch: info.epoch }
        }),
      )
      const pending = await call<Pending[]>('pendingMarks')
      const byKey = new Map(vouchers.rows.map((v) => [v.rowId, v]))
      const counts = new Map<string, number>()
      const seen = new Set<string>()
      const rows = entries.rows.filter((r) => {
        if (!r.markKey || seen.has(r.markKey)) return false
        seen.add(r.markKey)
        const key = r.voucherKey!
        counts.set(key, (counts.get(key) ?? 0) + 1)
        const v = byKey.get(key)
        if (v && r[20] !== '☑') {
          r.tag = v.tag
          r.note = v.note
        }
        return true
      })
      if (id === ticket.current)
        set({
          entries: rows,
          counts,
          pending,
          vouchers: vouchers.rows,
          epochs: [entries.epoch, vouchers.epoch],
        })
    }
    load().catch((e) => say(String(e)))
    return () => {
      ticket.current++
    }
  }, [p.visible, version, p.revision])
  const source = (r: RecordRow) =>
    whole ? r[3] : r[20] === '☑' ? '直接勾选' : '整张带出'
  const list = ((whole ? data?.vouchers : data?.entries) ?? []).filter(
    (r) => !direct || source(r) === '直接勾选',
  )
  const headers = [
    '日期',
    '凭证字号',
    whole ? '已勾分录' : '摘要',
    '勾选方式',
    '借方金额',
    '贷方金额',
    '审计标签',
    '审计备注',
  ]
  const row = (r: RecordRow) => [
    r[0],
    r[1],
    whole ? (data!.counts.get(r.rowId!) ?? 0) + ' / ' + r[5] : r[4],
    source(r),
    r[6],
    r[7],
    r.tag ?? '',
    r.note ?? '',
  ]
  async function save(r: RecordRow, patch?: { tag?: string; note?: string }) {
    const voucher = whole || source(r) === '整张带出'
    if (!patch && source(r) !== '直接勾选') return
    const key = whole ? r.rowId : voucher ? r.voucherKey : r.markKey
    try {
      say('保存中…')
      await call('mark', {
        epoch: data!.epochs[+voucher],
        tabId: p.tabId + '-' + Number(voucher),
        kind: voucher ? '凭证' : '分录',
        key,
        ...patch,
      })
      if (patch) {
        Object.assign(r, patch)
        if (voucher) {
          for (const x of data!.entries)
            if (x.voucherKey === key && x[20] !== '☑') Object.assign(x, patch)
          const v = data!.vouchers.find((x) => x.rowId === key)
          if (v) Object.assign(v, patch, { 3: '直接勾选' })
        }
        set({ ...data! })
      } else refresh((n) => n + 1)
      say('已保存')
    } catch (e) {
      say(String(e))
    }
  }
  return (
    <section className="stage">
      <div className="bar">
        {['分录清单', '凭证清单'].map((k, i) => (
          <button
            key={k}
            aria-pressed={whole === !!i}
            onClick={() => {
              choose(!!i)
              skip(0)
            }}
          >
            {k}
          </button>
        ))}
        <label>
          <input
            type="checkbox"
            checked={direct}
            onChange={() => {
              only(!direct)
              skip(0)
            }}
          />
          仅直接勾选
        </label>
        {list.length} 条<span>{msg}</span>
        <div className="spacer" />
        <button
          onClick={() =>
            writeTable([headers, ...list.map(row)]).catch((e) => say(String(e)))
          }
        >
          复制
        </button>
        <button
          onClick={() =>
            exportSheet(p.tabId, {
              title: whole ? '凭证清单' : '分录清单',
              headers,
              rows: list.map(row),
              colMeta: headers.map((_, i) => ({
                role: [4, 5].includes(i) ? 'amount' : 'text',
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
        整张带出的分录共用凭证备注。编辑涉及分录的凭证标签或备注将直接勾选该凭证。
      </div>
      <div className="sheet">
        {!!data?.pending.length && (
          <section>
            <b>重导挂起 · 请核对后重新关联</b>
            {data.pending.map((item) => (
              <PendingRow key={item.id} item={item} tabId={p.tabId} say={say} />
            ))}
          </section>
        )}
        <table>
          <thead>
            <tr>
              {headers.map((h) => (
                <th key={h}>{h}</th>
              ))}
              {!whole && <th>会计科目</th>}
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {list.slice(offset, offset + 100).map((r) => (
              <tr key={whole ? 'v' + r.rowId : 'e' + r.markKey}>
                {row(r)
                  .slice(0, 6)
                  .map((s, i) => (
                    <td
                      key={i}
                      title={s}
                      style={i === 2 ? { maxWidth: 220 } : undefined}
                      className={i > 3 ? 'num' : ''}
                      onDoubleClick={() =>
                        p.drill({ voucher: whole ? r.rowId : r.voucherKey })
                      }
                    >
                      {i > 3 ? <Money v={s} /> : s}
                    </td>
                  ))}
                <td>
                  <AuditTag value={r.tag} change={(tag) => save(r, { tag })} />
                </td>
                <td>
                  <input
                    aria-label="审计备注"
                    maxLength={80}
                    defaultValue={r.note}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') e.currentTarget.blur()
                    }}
                    onBlur={(e) => {
                      if (e.target.value !== (r.note ?? ''))
                        void save(r, { note: e.target.value })
                    }}
                  />
                </td>
                {!whole && (
                  <td title={account.path(r[2], r[3])}>
                    {account.label(r[2], r[3])}
                  </td>
                )}
                <td>
                  {source(r) === '直接勾选' && (
                    <button onClick={() => save(r)}>取消勾选</button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {list.length > 100 && (
        <div className="bar">
          <button disabled={!offset} onClick={() => skip(offset - 100)}>
            上一页
          </button>
          {offset + 1}
          <button
            disabled={offset + 100 >= list.length}
            onClick={() => skip(offset + 100)}
          >
            下一页
          </button>
        </div>
      )}
    </section>
  )
}
