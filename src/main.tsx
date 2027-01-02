import { 搜索下拉框 } from './components/搜索下拉框'
import { useState, useEffect, useRef } from 'react'
import { createRoot } from 'react-dom/client'
import { Channel, invoke } from '@tauri-apps/api/core'
import {
  copySelection,
  empty,
  type Query,
  type Result,
  type Rect,
  type Stats,
} from './ledger'
import { Grid } from './Grid'
import { Balance, Trend, Dupont } from './Analysis'
import './style.css'
import { Workspace } from './Workspace'
import { Brand } from './Brand'
import { Display, useSettings, useDisplay, amountText } from './偏好'

const tabs = ['序时账', '科目余额表', '趋势及异常波动分析', '杜邦分析']
const groups = [
  ['账套', '账套勾稽体检页', '导入结构映射', '打包或另存'],
  ['账簿', tabs[0], tabs[1], '明细账', '凭证查阅', '已勾选清单'],
  [
    '财务分析',
    '报表结构分析',
    '收入成本分析',
    '期间费用分析',
    '盈利能力分析',
    '偿债能力分析',
    '营运能力分析',
    '成长能力分析',
    '往来及集中度分析',
    tabs[2],
    tabs[3],
  ],
  ['报表', '资产负债表', '利润表'],
  ['设置', '显示偏好'],
]
const months = Array.from({ length: 12 }, (_, i) => i + 1)
const initial: Query = { size: 50000, year: 2026, from: 1, to: 12, ...empty }

function Sidebar({
  tab,
  go,
  exit,
}: {
  tab: number
  go: (t: number) => void
  exit: () => void
}) {
  const [small, collapse] = useState(false)
  const [folded, fold] = useState(['账套', '报表', '设置'])
  return (
    <aside className={small ? 'small' : ''}>
      <Brand small={small} toggle={() => collapse(!small)} />
      <nav>
        {groups.map(([g, ...items]) => {
          const closed = folded.includes(g)
          return (
            <section key={g}>
              <button
                title={g}
                aria-expanded={!closed}
                className="group"
                onClick={() => {
                  if (small) collapse(false)
                  fold(
                    !small && !closed
                      ? [...folded, g]
                      : folded.filter((x) => x !== g),
                  )
                }}
              >
                {small ? g.slice(0, 2) : g}
                {!small && <span>{closed ? '＋' : '−'}</span>}
              </button>
              {!closed &&
                !small &&
                items.map((label) => {
                  const i = tabs.indexOf(label)
                  return (
                    <button
                      key={label}
                      disabled={i < 0}
                      title={i < 0 ? '后续阶段开放' : label}
                      className={tab === i ? 'current' : ''}
                      onClick={() => go(i)}
                    >
                      {label}
                    </button>
                  )
                })}
            </section>
          )
        })}
      </nav>
      <button className="exit-demo" title="返回真实账套" onClick={exit}>
        {small ? '返回' : '返回真实账套'}
      </button>
    </aside>
  )
}

function App({
  exit,
  themeButton,
}: {
  exit: () => void
  themeButton: React.ReactNode
}) {
  const [tab, go] = useState(0)
  const [query, setQuery] = useState(initial)
  const [draft, edit] = useState(empty)
  const [composing, ime] = useState(false)
  const [result, show] = useState<Result>()
  const [rects, select] = useState<Rect[]>([])
  const [stats, measure] = useState<Stats>()
  const [task, status] = useState('')
  const [busy, loading] = useState(false)
  const [zoom, scale] = useState(1)
  const [copying, setCopying] = useState('')
  const job = useRef<AbortController | null>(null)
  const [back, save] = useState<{ q: Query; tab: number }>()
  const [epoch, period, summary] = result ?? []
  const q = query
  const prefs = useDisplay()
  const shown = (n?: number | null) =>
    n == null ? '—' : amountText(n / 100, prefs)
  const journal = tab === 0
  const totals = journal ? summary : period
  const stat = journal ? stats : undefined
  function change(next: Partial<Query>) {
    job.current?.abort()
    setQuery((old) => ({ ...old, ...next }))
  }
  useEffect(() => {
    if (composing || !q.size) return
    const handle = setTimeout(() => {
      if (
        draft.include !== q.include ||
        draft.exclude !== q.exclude ||
        draft.prefix !== q.prefix
      )
        change({
          include: draft.include,
          exclude: draft.exclude,
          prefix: draft.prefix,
        })
    }, 300)
    return () => clearTimeout(handle)
  }, [draft, composing, q])
  useEffect(() => {
    let active = true
    select([])
    measure(undefined)
    show(undefined)
    loading(true)
    status(q.size ? '正在生成查询结果…' : '正在关闭…')
    const request = q.size
      ? invoke<Result>('query', { q })
      : invoke<undefined>('close_book')
    request
      .then((r) => {
        if (active) {
          show(r)
          status(r ? '就绪' : '账套已关闭')
        }
      })
      .catch((e) => {
        if (active) status(String(e))
      })
      .finally(() => {
        if (active) loading(false)
      })
    return () => {
      active = false
    }
  }, [q])
  useEffect(() => {
    let active = true
    measure(undefined)
    if (!epoch || !rects.length) return
    const timer = setTimeout(
      () =>
        invoke<Stats>('statistics', { epoch, rects })
          .then((s) => {
            if (active) measure(s)
          })
          .catch((e) => {
            if (active) status(String(e))
          }),
      65,
    )
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [epoch, rects])
  function drill(prefix: string, month?: number) {
    save({ q, tab })
    edit({ ...empty, prefix })
    change({ ...empty, prefix, ...(month ? { from: month, to: month } : {}) })
    go(0)
  }
  async function copy(file = false, headers = false) {
    if (!epoch || !rects.length || job.current) return
    const controller = new AbortController()
    job.current = controller
    const action = file ? '导出' : '复制'
    setCopying(action)
    try {
      if (file) {
        const progress = new Channel<number>()
        progress.onmessage = (n) => {
          if (job.current === controller)
            status(n === 100 ? '请选择保存位置' : '正在导出 ' + n + '%')
        }
        controller.signal.onabort = () =>
          void invoke('cancel_export').catch((e) => status(String(e)))
        const done = await invoke<boolean>('export_tsv', {
          epoch,
          rects,
          progress,
        })
        status(
          done ? '已导出 TSV，导入 Excel 请将编码列设为文本' : '已取消导出',
        )
      } else {
        await copySelection(epoch, rects, controller.signal, status, headers)
      }
    } catch (e) {
      status(
        controller.signal.aborted
          ? '已取消' + action
          : action + '失败。' + String(e),
      )
    } finally {
      job.current = null
      setCopying('')
    }
  }
  function scope(patch: Partial<Query>) {
    save(undefined)
    edit(empty)
    change({ ...empty, ...patch })
  }
  return (
    <div className="shell demo">
      <Sidebar tab={tab} go={go} exit={exit} />
      <main>
        <header>
          <搜索下拉框
            aria-label="账套"
            value={q.size}
            onChange={(e) => scope({ size: +e.target.value })}
          >
            <option value={0}>打开模拟账套</option>
            {[5, 50, 250].map((n) => (
              <option key={n} value={n * 10000}>
                明川制造 · {n} 万行
              </option>
            ))}
          </搜索下拉框>
          <label>
            年度{' '}
            <搜索下拉框
              value={q.year}
              onChange={(e) => scope({ year: +e.target.value })}
            >
              {[2024, 2025, 2026].map((y) => (
                <option key={y}>{y}</option>
              ))}
            </搜索下拉框>
          </label>
          <label>
            期间{' '}
            <搜索下拉框
              aria-label="起始期间"
              value={q.from}
              onChange={(e) =>
                scope({
                  from: +e.target.value,
                  to: Math.max(q.to, +e.target.value),
                })
              }
            >
              {months.map((m) => (
                <option key={m} value={m}>
                  {m} 月
                </option>
              ))}
            </搜索下拉框>
          </label>
          至
          <搜索下拉框
            aria-label="结束期间"
            value={q.to}
            onChange={(e) =>
              scope({
                to: +e.target.value,
                from: Math.min(q.from, +e.target.value),
              })
            }
          >
            {months.map((m) => (
              <option key={m} value={m}>
                {m} 月
              </option>
            ))}
          </搜索下拉框>
          <span className="spacer" />
          <span className="badge">模拟数据</span>
          <搜索下拉框
            aria-label="表格缩放"
            value={zoom}
            onChange={(e) => scale(+e.target.value)}
          >
            {[0.9, 1, 1.1, 1.25].map((z) => (
              <option key={z} value={z}>
                {Math.round(z * 100)}%
              </option>
            ))}
          </搜索下拉框>
          <button onClick={() => scope({ size: 0 })} disabled={!q.size}>
            关闭账套
          </button>
          {themeButton}
          <div className="tabs">
            {tabs.map((name, i) => (
              <button
                key={i}
                className={i === tab ? 'active' : ''}
                onClick={() => go(i)}
              >
                {name}
              </button>
            ))}
          </div>
        </header>
        <div className="panel">
          {!q.size ? (
            <div className="closed">
              <h2>打开模拟账套</h2>
              {[5, 50, 250].map((n) => (
                <button
                  className="primary"
                  key={n}
                  onClick={() => scope({ size: n * 10000 })}
                >
                  {n} 万行
                </button>
              ))}
            </div>
          ) : (
            <>
              <section hidden={!journal}>
                <div className="tools">
                  {back && (
                    <button
                      onClick={() => {
                        go(back.tab)
                        const { include, exclude, prefix, sort } = back.q
                        edit({ include, exclude, prefix, sort })
                        change(back.q)
                        save(undefined)
                      }}
                    >
                      返回来源
                    </button>
                  )}
                  {(['include', 'exclude', 'prefix'] as const).map((key, i) => (
                    <input
                      key={key}
                      placeholder={
                        ['搜索摘要，支持中文', '排除摘要', '科目编码前缀'][i]
                      }
                      value={draft[key]}
                      onCompositionStart={() => ime(true)}
                      onCompositionEnd={(e) => {
                        edit({ ...draft, [key]: e.currentTarget.value })
                        ime(false)
                      }}
                      onChange={(e) =>
                        edit({ ...draft, [key]: e.target.value })
                      }
                      onKeyDown={(e) => {
                        if (
                          e.key === 'Enter' &&
                          !composing &&
                          !e.nativeEvent.isComposing
                        )
                          change({ ...draft, sort: q.sort })
                      }}
                    />
                  ))}
                  <button
                    className="primary"
                    onClick={() =>
                      change({
                        include: draft.include,
                        exclude: draft.exclude,
                        prefix: draft.prefix,
                      })
                    }
                  >
                    查询
                  </button>
                  <button
                    onClick={() => {
                      edit(empty)
                      change(empty)
                    }}
                  >
                    清除筛选
                  </button>
                  <button
                    disabled={!q.sort.length}
                    onClick={() => change({ sort: [] })}
                  >
                    恢复原序
                  </button>
                  <span className="spacer" />
                  <button
                    title="纯文本，前导零编码带零宽空格"
                    disabled={!rects.length || !!copying}
                    onClick={() => copy()}
                  >
                    复制值
                  </button>
                  <button
                    disabled={!rects.length || !!copying}
                    onClick={() => copy(true)}
                  >
                    导出 TSV
                  </button>
                </div>
                {epoch && summary ? (
                  <Grid
                    key={epoch}
                    epoch={epoch}
                    count={summary.count}
                    rects={rects}
                    setRects={select}
                    sort={q.sort}
                    onSort={(sort) => change({ sort })}
                    copy={(headers) => copy(false, headers)}
                    error={status}
                    zoom={zoom}
                  />
                ) : (
                  <p className="none">{task}</p>
                )}
              </section>
              {period && (
                <>
                  <section hidden={tab !== 1}>
                    <Balance data={period} drill={drill} />
                  </section>
                  <section hidden={tab !== 2}>
                    <Trend
                      data={period}
                      drill={drill}
                      from={q.from}
                      to={q.to}
                    />
                  </section>
                  <section hidden={tab !== 3}>
                    <Dupont data={period} drill={drill} />
                  </section>
                </>
              )}
            </>
          )}
        </div>
        <footer className="demo-footer">
          <div>
            <b>
              {(totals?.count ?? 0).toLocaleString()} 行 · {prefs.金额单位}
            </b>
            <span>借方合计　{shown(totals?.debit)}</span>
            <span>贷方合计　{shown(totals?.credit)}</span>
            <span className="spacer" />
            {busy && <progress />}
            <span role="status" title={task}>
              {task}
            </span>
            {copying && (
              <button onClick={() => job.current?.abort()}>
                取消{copying}
              </button>
            )}
          </div>
          <div>
            <span>求和　{shown(stat?.sum)}</span>
            <span>平均　{shown(stat?.avg)}</span>
            <span>计数　{stat?.count.toLocaleString() ?? '—'}</span>
            <span>数值计数　{stat?.numbers.toLocaleString() ?? '—'}</span>
            <span>最大值　{shown(stat?.max)}</span>
            <span>最小值　{shown(stat?.min)}</span>
          </div>
        </footer>
      </main>
    </div>
  )
}
function Root() {
  const [demo, setDemo] = useState(false)
  const display = useSettings()
  return demo ? (
    <Display.Provider value={display.prefs}>
      <App
        themeButton={display.themeButton}
        exit={() => {
          void invoke('close_book')
          setDemo(false)
        }}
      />
    </Display.Provider>
  ) : (
    <Workspace display={display} demo={() => setDemo(true)} />
  )
}
createRoot(document.getElementById('root')!).render(<Root />)
