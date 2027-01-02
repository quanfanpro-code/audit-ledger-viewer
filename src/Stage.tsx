import { 搜索下拉框 } from './components/搜索下拉框'
import { RulesCenter } from './views/映射规则中心'
import { Aging, AgingSource, AgingReviews } from './views/账龄分析'
import { useAccounts } from './format'
import { Benford } from './views/班福分析'
import { Opponent } from './views/对方科目分析'
import { Checks } from './views/勾稽体检'
import { Marked } from './views/已勾选清单'
import { MonthlyView } from './views/月度分析'
import { Reclass } from './views/往来重分类'
import { Statements } from './views/财务报表'
import type { YearRanges } from './components/PeriodPicker'
import { amount as formatAmount } from './format'
import { useDisplay, monetary } from './偏好'
import { useState, useEffect, useRef } from 'react'
import { Channel, invoke } from '@tauri-apps/api/core'
import { call } from './Import'
import { writeTable } from './ledger'
import './stage.css'
type Row = string[]
type Rule = {
  item: string
  kind: string
  side: number
  show: number
  add: number
}
type Group = {
  group: string
  source: string
  target: string
  dir: number
  on: boolean
}
type Settings = {
  disclosures: Record<string, string>
  enabled: boolean
  forms: Record<string, string>
  maps: Record<string, Rule>
  groups: Group[]
}
type Move = {
  origin?: [number, number]
  id: [number, string, string]
  point: number
  group: string
  source: string
  code: string
  object: string
  aux: string
  unassigned?: string
  auxKey: string
  auxKeys: string[]
  item: string
  target: string
  dir: number
  available: string
  tax: string | null
  amount: string
  pending: boolean
  include: boolean
  manual: boolean
}
export type Report = {
  pending: {
    code: string
    name: string
    opening: string | null
    closing: string | null
    dr: string
    cr: string
  }[]
  pendingVouchers?: Record<string, string[]>
  missingIncome: string[]
  reliability: Record<string, Record<string, string>>
  baseRev: string
  coverage: { from: number; to: number; ok: boolean; label: string }
  inputs: Record<string, string>
  version: string
  versions: Record<string, [number, number | null]>
  title: string
  settings: Settings
  names: Record<string, string>
  catalog: Record<string, Rule>
  accounts: Record<string, Rule>
  balance: Row[]
  income: Row[]
  trace: Row[]
  checks: Row[]
  detail: Move[]
  points: number[]
  balanceWarnings?: string[]
  incomeWarnings?: string[]
  warnings: string[]
}
type Page = {
  rows: Row[]
  total: string
  debit: string
  credit: string
  auto: boolean
}
type Drill = {
  unassigned?: string
  rawPeriod?: string
  adjustments?: string[]
  voucher?: string
  code?: string
  leading?: number
  codes?: string[]
  exactCode?: boolean
  aux?: string
  auxKeys?: string[]
  auxPeriodKeys?: [number, string][]
  businessOnly?: boolean
  exactAux?: boolean
  dimFilters?: [string, string][]
  from?: number
  to?: number
  side?: string
}
export type Props = {
  estimate?: boolean
  templates: () => void
  importPreview?: () => void
  openOriginal?: (id?: number, line?: number) => void
  periods: string[]
  yearRanges: YearRanges
  bookPath: string
  openPage: (name: string, drill?: Drill) => void
  initialCode?: string
  changeCategory?: (name: string) => void
  visible: boolean
  revision: number
  tabId: string
  initialTab?: string
  active: boolean
  override?: boolean
  adjust: (v: boolean | undefined) => void
  range?: [number, number]
  setRange: (v: [number, number]) => void
  name: string
  start: number
  end: number
  source: (s: string, n: string) => void
  close: () => void
  drill: (v: Drill) => void
  // 账龄专页回调：打开/更新余额来源页签、清空后关闭来源页签、复用或新建分析页签。
  openSource?: (payload: object) => void
  closeSource?: () => void
  openTab?: (name: string) => void
  sourcePayload?: string
}
const dateStr = (p: number) => String(p).slice(0, 4) + '-' + String(p).slice(4)
export function Stage(props: Props) {
  if (props.name === '账龄分析') return <Aging {...props} />
  if (props.name === '余额来源') return <AgingSource {...props} />
  if (props.name === '账龄核实记录') return <AgingReviews {...props} />
  if (
    ['科目映射', '重分类规则', '跨年科目对照'].includes(props.initialTab ?? '')
  )
    return <RulesCenter {...props} />
  if (props.name === '班福分析') return <Benford {...props} />
  if (props.name === '体检') return <Checks {...props} />
  if (props.name.endsWith('清单')) return <Marked {...props} />
  if (props.name === '对方科目分析') return <Opponent {...props} />
  if (props.name === '月间分析') return <MonthlyView {...props} />
  if (props.name === '往来重分类') return <Reclass {...props} />
  if (props.name === '财务报表' && props.initialTab !== '科目映射')
    return <Statements {...props} />
  return <StageView {...props} />
}
function StageView({
  initialCode,
  revision,
  initialTab,
  visible,
  tabId,
  name,
  start,
  end,
  close,
  drill,
  range,
  setRange,
}: Props) {
  const subjects = useAccounts()
  const prefs = useDisplay()
  const [from, begin] = useState(
      range?.[0] ?? Math.max(start, Math.floor(end / 100) * 100 + 1),
    ),
    [to, finish] = useState(range?.[1] ?? end)
  const [tab, view] = useState(
    initialTab === '分配明细' ? '分配明细' : '结转依据',
  )
  const tags = tab === '结转依据',
    [page, setPage] = useState<Page>()
  const [offset, skip] = useState(0),
    [selected, select] = useState(''),
    [amt, amount] = useState('')
  const [busy, wait] = useState(false),
    [error, err] = useState(''),
    [message, msg] = useState(''),
    [status, state] = useState('')
  const [code, account] = useState(initialCode ?? ''),
    [aux, dimension] = useState(''),
    [other, opposite] = useState(''),
    [pending, review] = useState(false)
  const [key, voucher] = useState(''),
    [lines, original] = useState<[number, string, string, string][]>([]),
    [alloc, allocate] = useState<[number, number, string][]>([])
  const ticket = useRef(0)

  function reset() {
    skip(0)
    select('')
    amount('')
    voucher('')
  }
  const request = { from, to, code, other, aux, pending, tags }
  async function run(fn: () => Promise<void>) {
    err('')
    msg('')
    wait(true)
    try {
      await fn()
    } catch (e) {
      err(String(e))
    } finally {
      wait(false)
    }
  }
  async function load(extra: object = {}) {
    const n = ++ticket.current
    await run(async () => {
      const x = await call<Page>('pairs', { ...request, offset: 0, ...extra })
      if (n === ticket.current) setPage(x)
    })
  }
  useEffect(() => {
    if (visible) {
      reset()
      setPage(undefined)
      void load()
    }
  }, [from, to, tags, pending, revision, visible])
  useEffect(() => {
    if (!visible || tags) return
    let active = true
    let prior = ''
    const refresh = async () => {
      try {
        const s = await call<string>('split')
        if (!active) return
        state(s)
        if (s.startsWith('已完成') && s !== prior) void load({ offset })
        prior = s
      } catch (e) {
        if (active) err(String(e))
      }
    }
    void refresh()
    const id = setInterval(refresh, 850)
    return () => {
      active = false
      clearInterval(id)
    }
  }, [visible, tags, from, to, offset, code, other, aux, pending])
  const split = (data: object) =>
    run(async () => {
      state(await call<string>('split', data))
      if ('auto' in data)
        setPage((p) => p && { ...p, auto: Boolean(data.auto) })
    })
  const headers =
    '原始期间 凭证 原行ID 来源行 编码 科目 摘要 辅助 对方科目 对方ID 借方金额 贷方金额 结转净额 依据'.split(
      ' ',
    )
  if (!tags) headers.push('对方来源行')
  const rows = (page?.rows ?? []).map((r) => [
    ...r.slice(0, 14),
    ...(!tags ? [r[15]] : []),
    r[14],
  ])

  const current = rows.find((r) => r[2] === selected)
  const size = 500,
    total = Number(page?.total ?? 0)

  const [exporting, progressText] = useState('')
  async function output(copy: boolean) {
    if (!copy) {
      const progress = new Channel<number>()
      progress.onmessage = (n) => progressText('已处理 ' + n + ' 行')
      progressText('按已提交账套生成分表…')
      try {
        const format =
          total > 500000
            ? window.confirm(
                '超大 XLSX 在 Excel 中打开较慢。确定导出轻量 CSV，取消则继续 XLSX。导入 CSV 时请将编码列设为文本。',
              )
              ? 'csv'
              : 'xlsx'
            : 'xlsx'
        const v = await invoke<{ path: string } | null>('save_table', {
          a: { ...request, pairs: true, format, tabId, jobId: tabId },
          progress,
        })
        msg(v ? '已导出 ' + v.path : '取消导出')
      } finally {
        progressText('')
      }
      return
    }
    const data: Row[] = []
    for (let i = 0; i < total; i += 500) {
      const x = await call<Page>('pairs', { ...request, offset: i })
      data.push(
        ...x.rows.map((r) => [...r.slice(0, 14), ...(!tags ? [r[15]] : [])]),
      )
    }
    await writeTable([headers, ...data])
    msg('已复制 ' + data.length + ' 行')
  }
  return (
    <section className="stage">
      <div className="line">
        <button onClick={close}>返回查账</button>
        <strong>{name}</strong>
        <input
          type="month"
          aria-label="起始月份"
          value={dateStr(from)}
          onChange={(e) => {
            const n = +e.target.value.replace('-', '')
            begin(n)
            setRange([n, to])
          }}
        />{' '}
        至{' '}
        <input
          aria-label="截止月份"
          type="month"
          value={dateStr(to)}
          onChange={(e) => {
            const n = +e.target.value.replace('-', '')
            finish(n)
            setRange([from, n])
          }}
        />
        <button
          className="primary"
          disabled={busy}
          onClick={() => {
            reset()
            void load()
          }}
        >
          刷新
        </button>
        <div className="spacer" />
        <button
          disabled={!rows.length || busy}
          onClick={() => run(() => output(true))}
        >
          复制筛选结果
        </button>
        <button
          disabled={!rows.length || busy}
          onClick={() => run(() => output(false))}
        >
          导出 XLSX
        </button>
      </div>
      <div className="line secondary">
        {['结转依据', '分配明细'].map((k) => (
          <button
            className={tab === k ? 'active' : ''}
            key={k}
            onClick={() => {
              reset()
              view(k)
            }}
          >
            {k}
          </button>
        ))}
      </div>
      <div className="line">
        <input
          aria-label={'科目或编码'}
          placeholder={'科目或编码'}
          value={code}
          onChange={(e) => account(e.target.value)}
        />
        {!tags && (
          <input
            placeholder="对方科目"
            value={other}
            onChange={(e) => opposite(e.target.value)}
          />
        )}
        <input
          placeholder="辅助项目"
          value={aux}
          onChange={(e) => dimension(e.target.value)}
        />
        <button
          onClick={() => {
            reset()
            void load()
          }}
        >
          筛选
        </button>
        <label>
          <input
            type="checkbox"
            checked={pending}
            onChange={(e) => review(e.target.checked)}
          />
          仅待核
        </label>
        <button onClick={() => split({ start: true })}>开始全量拆分</button>
        <button onClick={() => split({ stop: true })}>取消任务</button>
        <label>
          <input
            type="checkbox"
            checked={!!page?.auto}
            onChange={(e) => split({ auto: e.target.checked })}
          />
          导入后后台运行
        </label>
        {status || '未开启'}
      </div>
      <div className="line">
        <b>
          借方 {page?.debit}　贷方 {page?.credit}
        </b>
        　{tags ? '选原行确认结转，填 0 取消' : '借贷分列，不重复相加'}
        {current &&
          (tags ? (
            <>
              <input
                placeholder="确认金额（正数）"
                value={amt}
                onChange={(e) => amount(e.target.value)}
              />
              <button
                onClick={() =>
                  run(async () => {
                    await call('tags', { id: +current[2], amount: amt })
                    await load({ offset })
                    msg('已更新结转口径')
                  })
                }
              >
                确认结转
              </button>
            </>
          ) : (
            <>
              <button
                onClick={() => split({ start: true, key: current.at(-1) })}
              >
                重新拆分
              </button>
              <button
                onClick={() =>
                  run(async () => {
                    const k = current.at(-1)!
                    original(await call('original', { key: k }))
                    voucher(k)
                    allocate([])
                  })
                }
              >
                人工拆分
              </button>
            </>
          ))}
      </div>
      {key && (
        <div className="line">
          {alloc.map(([a, b, x], i) => (
            <span key={i}>
              {[a, b].map((k, j) => (
                <搜索下拉框
                  key={j}
                  value={k}
                  onChange={(e) => {
                    const next = structuredClone(alloc)
                    next[i][j] = +e.target.value
                    allocate(next)
                  }}
                >
                  {lines.map(([id, n, v, code]) => (
                    <option key={id} value={id}>
                      {id} {subjects.label(code, n)} {v}
                    </option>
                  ))}
                </搜索下拉框>
              ))}
              <input
                placeholder="金额"
                value={x}
                onChange={(e) => {
                  const n = structuredClone(alloc)
                  n[i][2] = e.target.value
                  allocate(n)
                }}
              />
              <button onClick={() => allocate(alloc.filter((_, j) => i !== j))}>
                撤行
              </button>
            </span>
          ))}
          <button
            onClick={() =>
              allocate([...alloc, [lines[0][0], lines.at(-1)![0], '']])
            }
          >
            添加分配
          </button>
          <button
            onClick={() =>
              run(async () => {
                await call('manual', { key, pairs: alloc })
                voucher('')
                await load({ offset })
              })
            }
          >
            核验并保存
          </button>
          <button onClick={() => voucher('')}>关闭</button>
        </div>
      )}
      {exporting && (
        <div className="feedback">
          {exporting}{' '}
          <button onClick={() => void invoke('stop_job', { jobId: tabId })}>
            取消导出
          </button>
        </div>
      )}
      {(busy || message || error) && (
        <div className={error ? 'fault' : 'feedback'}>
          {error || (busy ? '正在处理…' : message)}
        </div>
      )}
      <div className="sheet">
        <table>
          <thead>
            <tr>
              <th>选择</th>
              {headers.map(
                (h, j) => ![2, 9].includes(j) && <th key={h}>{h}</th>,
              )}
            </tr>
          </thead>
          <tbody>
            {rows.map((r, i) => (
              <tr key={i} className={selected === r[2] ? 'picked' : ''}>
                <td>
                  <input
                    type="radio"
                    checked={selected === r[2]}
                    onChange={() => select(r[2])}
                  />
                </td>
                {r.slice(0, headers.length).map((raw, j) => {
                  const x =
                    j === 5
                      ? subjects.name(r[4], raw)
                      : j === 8
                        ? subjects.name(page!.rows[i][16], raw)
                        : raw
                  if (j === 2 || j === 9) return null
                  const value = monetary.test(headers[j])
                    ? formatAmount(x, prefs)
                    : undefined
                  return (
                    <td
                      key={j}
                      title={x}
                      className={
                        /^-?[\d,]+(?:\.\d+)?%?$/.test(x)
                          ? value?.red
                            ? 'num negative'
                            : 'num'
                          : ''
                      }
                      onDoubleClick={() => drill({ voucher: r.at(-1) })}
                    >
                      {value?.text ?? (x || '—')}
                    </td>
                  )
                })}
              </tr>
            ))}
          </tbody>
        </table>
        {!rows.length && !busy && (
          <p>{!tags ? '尚无分配明细，可手动开始全量拆分' : '当前条件无数据'}</p>
        )}
      </div>
      <div className="line secondary">
        <small>
          {prefs.操作提示 === '开启' ? '双击金额联查　' : ''}
          借贷分别汇总，不合计双边
        </small>
        <div className="spacer" />
        {total} 条　{total ? offset + 1 : 0}–{Math.min(offset + size, total)}
        {[-1, 1].map((k) => (
          <button
            key={k}
            disabled={busy || (k < 0 ? !offset : offset + size >= total)}
            onClick={() => {
              skip(offset + k * size)
              void load({ offset: offset + k * size })
            }}
          >
            {k < 0 ? '上一页' : '下一页'}
          </button>
        ))}
      </div>
    </section>
  )
}
