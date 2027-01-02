import { 搜索下拉框 } from './搜索下拉框'
import { useState, useLayoutEffect, useRef } from 'react'
import { Channel, invoke } from '@tauri-apps/api/core'
import { allowedItems, call } from '../Import'
import { useAccounts, amount } from '../format'
import { useDisplay } from '../偏好'
import type { Report } from '../Stage'
export async function exportSheet(tabId: string, snapshot: object) {
  const r = await invoke<{ path: string } | null>('save_table', {
    a: { tabId, jobId: tabId, snapshot },
    progress: new Channel<number>(),
  })
  return r ? '已导出 ' + r.path : '已取消导出'
}
export function Money({ v }: { v?: string | number | null }) {
  const a = amount(v, useDisplay())
  return (
    <span title={a.title} className={'num ' + (a.red ? 'neg' : '')}>
      {a.text}
    </span>
  )
}
export function optionsFor(r: Report, codes: string[]) {
  const items = Object.keys(r.catalog)
  return allowedItems(
    items,
    codes.map((code) =>
      items.filter((item) => {
        const name = r.names[code]
        if (/^合同履约成本(?:减值准备)?(?:$|[ /_\\-])/.test(name))
          return ['存货', '其他非流动资产'].includes(item)
        if (
          !/^(信用减值损失|资产减值损失|管理费用|营业外支出|营业外收入)/.test(
            name,
          ) &&
          /坏[账帐]准备|坏[账帐]$|合同资产减值准备/.test(name)
        )
          return r.catalog[item].kind === '资产'
        return true
      }),
    ),
  )
}
type Preview = {
  baseRev: string
  changes: {
    item: string
    before: string | null
    after: string | null
    formula: boolean
  }[]
  profitDelta: string | null
}
type Change = {
  year: number
  from: number
  to: number
  version: string
  baseRev: string
  patch: { code: string; item: string | null | Report['accounts'][string] }[]
}
export function useMapping() {
  const [undo, set] = useState<Change>(),
    [busy, wait] = useState(false),
    [error, warn] = useState('')
  async function save(req: Change, inverse?: Change['patch']) {
    wait(true)
    warn('')
    try {
      const r = await call<{ baseRev: string }>('patchMapping', {
        ...req,
        fast: true,
      })
      set(inverse ? { ...req, baseRev: r.baseRev, patch: inverse } : undefined)
      return true
    } catch (e) {
      warn(String(e))
      return false
    } finally {
      wait(false)
    }
  }
  return {
    save,
    busy,
    error,
    button: (
      <>
        {undo && (
          <button disabled={busy} onClick={() => save(undo)}>
            撤销修改
          </button>
        )}
        {error && <span className="bad">{error}</span>}
      </>
    ),
  }
}
export function Mapping({
  r,
  codes,
  actions,
  done,
}: {
  r: Report
  codes: string[]
  actions: ReturnType<typeof useMapping>
  done: () => void
}) {
  const { from, to } = r.coverage
  const year = Math.floor(to / 100),
    version = r.version
  const [item, choose] = useState(''),
    [preview, set] = useState<Preview>(),
    [error, warn] = useState('')
  const account = useAccounts()
  const [filter, search] = useState('')
  const choices = optionsFor(r, codes)
  const ordered = new Set([...r.balance, ...r.income].map(([name]) => name))
  for (const name of choices) ordered.add(name)
  const matches = [...ordered].filter(
    (name) => choices.includes(name) && name.includes(filter.trim()),
  )
  const suggested = r.accounts[codes[0]]?.item
  const recommend =
    matches.includes(suggested) &&
    codes.every(
      (code) => !r.settings.maps[code] && r.accounts[code]?.item === suggested,
    )
  const groups = ['资产', '负债', '权益', '收入', '费用']
  const seq = useRef(0)
  const [previewing, setPreviewing] = useState(false)
  const pending = new Set(r.pending.map((a) => a.code))
  const key = codes.join(',')
  type Rule = Report['accounts'][string]
  const [custom, change] = useState<Partial<Rule>>({})
  const rule = r.catalog[item]
  const patch = codes.map((code) => {
    const old = r.settings.maps[code]
    const base = old?.item === item ? old : rule
    return { code, item: base && rule ? { ...base, item, ...custom } : item }
  })
  useLayoutEffect(() => {
    set(undefined)
    warn('')
    setPreviewing(false)
    return () => {
      seq.current++
    }
  }, [item, key, r, custom])
  async function previewImpact() {
    const id = ++seq.current
    warn('')
    setPreviewing(true)
    try {
      const v = await call<Preview>('previewMapping', {
        year,
        from,
        to,
        version,
        patch,
      })
      if (id !== seq.current) return
      if (v.baseRev !== r.baseRev) warn('映射已变化，请刷新后重新预览')
      else set(v)
    } catch (e) {
      if (id === seq.current) warn(String(e))
    } finally {
      if (id === seq.current) setPreviewing(false)
    }
  }
  async function prior() {
    const id = ++seq.current
    setPreviewing(false)
    try {
      const x = await call<Report>('reports', {
        from: (year - 1) * 100 + 1,
        to: (year - 1) * 100 + 12,
        readOnly: true,
      })
      if (id !== seq.current) return
      const old = x.accounts[codes[0]]?.item
      if (
        !old ||
        !choices.includes(old) ||
        codes.some(
          (c) => x.names[c] !== r.names[c] || x.accounts[c]?.item !== old,
        )
      )
        throw Error('上年没有同名同码且可共同沿用的归属')
      change({})
      choose(old)
    } catch (e) {
      if (id === seq.current) warn(String(e))
    }
  }
  return (
    <section>
      <h3>修改归属 · 仅影响 {year} 年</h3>
      {codes.length > 5 && <b>已选 {codes.length} 个科目</b>}
      <div className={codes.length > 5 ? 'mapping-list' : undefined}>
        {codes.map((c) => (
          <div key={c} className="pair">
            <span>{account.label(c, r.names[c])}</span>
            {r.accounts[c]?.item ||
              (pending.has(c) ? '待映射' : '余额为零 · 免映射')}
          </div>
        ))}
      </div>
      <div className="pair">
        <input
          type="search"
          aria-label="筛选报表项目"
          placeholder="筛选报表项目"
          value={filter}
          onChange={(e) => search(e.target.value)}
        />
        <span role="status">
          {filter.trim() &&
            (matches.length === 1 ? matches[0] : `匹配 ${matches.length} 项`)}
        </span>
      </div>
      <div className="pair">
        归入项目
        <搜索下拉框
          aria-label="归入项目"
          value={item}
          onChange={(e) => {
            change({})
            choose(e.target.value)
          }}
        >
          {['', '恢复默认', '取消映射'].map((k) => (
            <option value={k} key={k}>
              {k || '请选择报表项目'}
            </option>
          ))}
          {rule && !matches.includes(item) && (
            <option hidden value={item}>
              {item}
            </option>
          )}
          {recommend && (
            <optgroup label="推荐">
              <option value={suggested}>{suggested}</option>
            </optgroup>
          )}
          {groups.map((kind) => {
            const items = matches.filter(
              (name) => r.catalog[name].kind === kind,
            )
            return (
              items.length > 0 && (
                <optgroup
                  key={kind}
                  label={
                    kind === '权益' && version.startsWith('民非')
                      ? '净资产'
                      : kind
                  }
                >
                  {items.map((name) => (
                    <option key={name} value={name}>
                      {name}
                    </option>
                  ))}
                </optgroup>
              )
            )
          })}
        </搜索下拉框>
      </div>
      <div className="bar">
        {rule && (
          <details>
            <summary>高级设置</summary>
            {(['side', 'show', 'add'] as const).map((k, i) => {
              const values = patch.map((x) =>
                typeof x.item === 'object' ? x.item[k] : undefined,
              )
              const current = values.every((x) => x === values[0])
                ? values[0]
                : ''
              return (
                <label key={k}>
                  {['取数方向', '列示方向', '参与合计'][i]}
                  <搜索下拉框
                    value={current}
                    onChange={(e) =>
                      change({ ...custom, [k]: +e.target.value })
                    }
                  >
                    {current === '' && (
                      <option value="" disabled>
                        保留各自设置
                      </option>
                    )}
                    <option value={1}>{['借减贷', '正号', '加'][i]}</option>
                    <option value={-1}>{['贷减借', '负号', '减'][i]}</option>
                    {k === 'add' && <option value={0}>不参与</option>}
                  </搜索下拉框>
                </label>
              )
            })}
          </details>
        )}
        <button onClick={prior}>沿用上年</button>
        <button onClick={() => choose('恢复默认')}>恢复默认</button>
        <button onClick={() => choose('取消映射')}>取消映射</button>
      </div>
      {item && (
        <div className="bar">
          <button
            className="primary"
            disabled={actions.busy}
            onClick={async () => {
              if (
                await actions.save(
                  {
                    year,
                    from,
                    to,
                    version,
                    patch,
                    baseRev: preview?.baseRev ?? r.baseRev,
                  },
                  codes.map((code) => ({
                    code,
                    item: r.settings.maps[code] ?? null,
                  })),
                )
              )
                done()
            }}
          >
            确认修改
          </button>
          <button disabled={previewing || actions.busy} onClick={previewImpact}>
            {previewing ? '预览中…' : '预览影响'}
          </button>
        </div>
      )}
      {error && <div className="fault">{error}</div>}
      {preview && (
        <>
          <div className="band">
            改前 → 改后 ·{' '}
            {preview.changes.some((x) => x.formula)
              ? '影响自定义公式'
              : '自定义公式金额无变化'}
          </div>
          {preview.changes.map((x, i) => (
            <div key={i} className="pair">
              <span>{x.item}</span>
              <span>
                <Money v={x.before} /> → <Money v={x.after} />
              </span>
            </div>
          ))}
          <div className="pair">
            <b>净利润影响</b>
            <Money v={preview.profitDelta} />
          </div>
        </>
      )}
      {actions.error && <div className="fault">{actions.error}</div>}
    </section>
  )
}
