import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { AuditTag } from './已勾选清单'
import { call } from '../Import'
import { useAccounts, amount, uppercase } from '../format'
import { useDisplay } from '../偏好'
import { Drawer } from '../components/Drawer'
import { ContextMenu, type Actions } from '../components/ContextMenu'
import { writeTable } from '../ledger'
import type { RecordRow, Position } from '../Grid'
import type { Info } from '../Workspace'
import { decimal4, units4, displayParts } from './科目余额表'
import { dimText } from './辅助账'

export type Hit = { matches?: string[]; v: string; source: string; count: number }
const scopes = {
  filter: '筛选结果',
  all: '全账顺序',
  account: '同科目',
  party: '同客商',
}
type Scope = keyof typeof scopes
export type Origin = {
  tabId: string
  epoch: number
  source: string
  scope: Scope
  key: string
  query: object
}
export type Nav = {
  index: number
  total: number
  current: Hit
  prev?: Hit
  next?: Hit
}
export async function voucherNav(origin: Origin, step = 0, current?: Nav) {
  const { query, ...args } = origin
  async function locate() {
    if (!args.epoch) {
      const result = await call<Info>('query', { tabId: args.tabId, q: query })
      args.epoch = result.epoch
    }
    return call<Nav>('voucherNav', args)
  }
  const turn = (nav: Nav) =>
    call<Nav>('voucherAt', { ...args, index: nav.index + step })
  let nav: Nav
  try {
    nav = step && current ? await turn(current) : await locate()
  } catch (e) {
    if (!/请刷新页签|结果已更新/.test(String(e))) throw e
    // 从下钻页返回时，原页签可能已查询其他明细。独立重建原筛选，按凭证重新定位。
    args.tabId = args.tabId.replace(/-nav$/, '') + '-nav'
    args.epoch = 0
    nav = await locate()
    if (step) nav = await turn(nav)
  }
  return { nav, origin: { ...args, query, key: nav.current.v } }
}
type NumberKey = { v: string; no: string }
type Numbers = { count: number; numbers: NumberKey[] }
type Path = { year: number; rawp: string; word: string }
const catalog = <T,>(params: object) => call<T>('voucherCatalog', params)
const periodLabel = (raw: string) =>
  /^\d{6}$/.test(raw)
    ? raw.slice(0, 4) +
      '-' +
      raw.slice(4) +
      (+raw.slice(4) > 12 ? ' 调整期' : '')
    : raw + ' 调整期'
const numbers = (path: Path, offset: number, search = '', limit = 80) =>
  catalog<Numbers>({ ...path, offset, search, limit })
export async function directory(
  v: string,
  choice: Partial<Path> = {},
  last = false,
  fast = false,
) {
  if (fast && v) {
    const [rawp, word, no] = JSON.parse(v)
    const year = +String(rawp).slice(0, 4)
    return {
      years: [year],
      periods: [String(rawp)],
      words: [String(word)],
      path: { year, rawp: String(rawp), word: String(word) },
      current: { v, no: String(no) },
      index: 0,
      count: 1,
      numbers: [{ v, no: String(no) }],
    }
  }
  const { years } = await catalog<{ years: number[] }>({})
  if (!years.length) return
  const [period, word] = v ? JSON.parse(v) : []
  const year =
    choice.year ??
    (period ? +String(period).slice(0, 4) : years.at(last ? -1 : 0)!)
  const { periods } = await catalog<{ periods: string[] }>({ year })
  const rawp =
    choice.rawp ?? (period ? String(period) : periods.at(last ? -1 : 0)!)
  const { words } = await catalog<{ words: string[] }>({ year, rawp })
  const path = {
    year,
    rawp,
    word: choice.word ?? word ?? words.at(last ? -1 : 0)!,
  }
  let page = await numbers(path, 0, '', 512)
  if (!page.count) return
  let index = v ? page.numbers.findIndex((x) => x.v === v) : 0
  for (let start = 512; index < 0 && start < page.count; start += 512) {
    const next = await numbers(path, start, '', 512)
    page.numbers.push(...next.numbers)
    index = page.numbers.findIndex((x) => x.v === v)
  }
  if (index < 0) throw Error('原凭证不在当前目录，请刷新账套')
  let current = page.numbers[index]
  if (last) {
    index = page.count - 1
    current = (await numbers(path, index)).numbers[0]
  }
  return { years, periods, words, path, current, index, ...page }
}
export type Directory = NonNullable<Awaited<ReturnType<typeof directory>>>
async function adjacent(d: Directory, step: number) {
  const i = d.index + step
  if (i >= 0 && i < d.count)
    return d.numbers[i] ?? (await numbers(d.path, i)).numbers[0]
  const { year, rawp, word } = d.path
  const w = d.words[d.words.indexOf(word) + step],
    p = d.periods[d.periods.indexOf(rawp) + step],
    y = d.years[d.years.indexOf(year) + step]
  if (w === undefined && !p && !y) return
  return (
    await directory(
      '',
      w !== undefined
        ? { year, rawp, word: w }
        : p
          ? { year, rawp: p }
          : { year: y },
      step < 0,
    )
  )?.current
}
function NumberList({
  d,
  pick,
  close,
  error,
}: {
  d: Directory
  pick: (v: string) => void
  close: () => void
  error: (s: string) => void
}) {
  const [search, find] = useState(''),
    [list, set] = useState<Numbers>({ count: 0, numbers: [] })
  useEffect(() => {
    let active = true
    set({ count: 0, numbers: [] })
    numbers(d.path, 0, search)
      .then((v) => {
        if (active) set(v)
      })
      .catch((e) => error(String(e)))
    return () => {
      active = false
    }
  }, [search])
  return (
    <div
      className="dismiss"
      onClick={(e) => {
        if (e.target === e.currentTarget) close()
      }}
      onKeyDown={(e) => {
        if (e.key === 'Escape') close()
      }}
    >
      <div
        className="popup voucher-list"
        style={{
          left: Math.min(
            innerWidth - 212,
            document
              .querySelector('main.front .number-picker')
              ?.getBoundingClientRect().left ?? 0,
          ),
          top: 68,
        }}
      >
        <input
          autoFocus
          aria-label="搜索凭证号"
          placeholder="输入凭证号"
          value={search}
          onChange={(e) => find(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
              const hit = list.numbers.find((x) => x.no === search)
              if (hit) pick(hit.v)
            }
          }}
        />
        {list.numbers.map((x) => (
          <button key={x.v} className="digits" onClick={() => pick(x.v)}>
            {x.no}
          </button>
        ))}
        {!list.count && <small>没有匹配的凭证号</small>}
        {list.count > list.numbers.length && (
          <button
            onClick={() =>
              numbers(d.path, list.numbers.length, search)
                .then((v) =>
                  set({ ...v, numbers: list.numbers.concat(v.numbers) }),
                )
                .catch((e) => error(String(e)))
            }
          >
            加载更多
          </button>
        )}
      </div>
    </div>
  )
}
export function VoucherTools({
  d: initial,
  origin,
  nav,
  direct,
  jump,
  active,
  error,
}: {
  d: Directory
  direct: Origin
  origin?: Origin
  nav?: Nav
  jump: (v: string, origin?: Origin, nav?: Nav) => void
  active: boolean
  error: (s: string) => void
}) {
  const [open, show] = useState(false)
  const [options, setOptions] = useState<Directory>()
  const d = options?.current.v === initial.current.v ? options : initial
  const { year, rawp, word } = d.path
  useEffect(() => {
    if (!origin) return
    let live = true
    async function fill() {
      const { years } = await catalog<{ years: number[] }>({})
      const { periods } = await catalog<{ periods: string[] }>({ year })
      const { words } = await catalog<{ words: string[] }>({ year, rawp })
      if (live) setOptions({ ...initial, years, periods, words })
    }
    fill().catch((e) => live && error(String(e)))
    return () => {
      live = false
    }
  }, [initial])
  const move = (o: Origin, step = 0) =>
    voucherNav(o, step, nav)
      .then((result) => jump(result.nav.current.v, result.origin, result.nav))
      .catch((e) => error(String(e)))
  const select = (path: Partial<Path>) =>
    directory('', path)
      .then((next) => {
        if (next) jump(next.current.v)
      })
      .catch((e) => error(String(e)))
  function turn(step: number) {
    if (origin) {
      if (nav && (step < 0 ? nav.prev : nav.next)) void move(origin, step)
    } else
      adjacent(d, step)
        .then((next) => {
          if (next) jump(next.v)
        })
        .catch((e) => error(String(e)))
  }
  useEffect(() => {
    if (!active || open) return
    function key(e: KeyboardEvent) {
      if (
        document.querySelector('dialog[open],.dismiss') ||
        e.target instanceof HTMLInputElement
      )
        return
      if (['[', ']', 'PageUp', 'PageDown'].includes(e.key)) {
        e.preventDefault()
        turn(['[', 'PageUp'].includes(e.key) ? -1 : 1)
      }
    }
    window.addEventListener('keydown', key)
    return () => window.removeEventListener('keydown', key)
  })
  return (
    <>
      <button
        aria-label="上一张"
        disabled={
          origin
            ? !nav?.prev
            : d.index === 0 &&
              d.words[0] === word &&
              d.periods[0] === rawp &&
              d.years[0] === year
        }
        onClick={() => turn(-1)}
      >
        ‹ 上一张
      </button>
      <select
        aria-label="凭证年度"
        value={year}
        onChange={(e) => void select({ year: +e.target.value })}
      >
        {d.years.map((x) => (
          <option key={x}>{x}</option>
        ))}
      </select>
      <select
        aria-label="凭证期间"
        value={rawp}
        onChange={(e) => void select({ year, rawp: e.target.value })}
      >
        {d.periods.map((x) => (
          <option key={x} value={x}>
            {periodLabel(x)}
          </option>
        ))}
      </select>
      <select
        aria-label="凭证字"
        value={word}
        onChange={(e) => void select({ year, rawp, word: e.target.value })}
      >
        {d.words.map((x) => (
          <option key={x} value={x}>
            {x || '无凭证字'}
          </option>
        ))}
      </select>
      <button
        className="number-picker digits"
        aria-label="凭证号"
        onClick={() => show(true)}
      >
        {d.current.no} ▾
      </button>
      {open && (
        <NumberList
          d={d}
          error={error}
          close={() => show(false)}
          pick={(v) => {
            show(false)
            jump(v)
          }}
        />
      )}
      <button
        aria-label="下一张"
        disabled={
          origin
            ? !nav?.next
            : d.index === d.count - 1 &&
              d.words.at(-1) === word &&
              d.periods.at(-1) === rawp &&
              d.years.at(-1) === year
        }
        onClick={() => turn(1)}
      >
        下一张 ›
      </button>
      <span>
        {origin
          ? nav
            ? scopes[origin.scope] +
              '第 ' +
              (nav.index + 1) +
              ' / ' +
              nav.total +
              ' 张'
            : '正在定位…'
          : '本字第 ' + (d.index + 1) + ' / ' + d.count + ' 张'}
      </span>
      <select
        aria-label="翻页范围"
        value={origin?.scope ?? 'all'}
        onChange={(e) =>
          void move({ ...(origin ?? direct), scope: e.target.value as Scope })
        }
      >
        {Object.entries(scopes).map(([key, label]) => (
          <option key={key} value={key}>
            {label}
          </option>
        ))}
      </select>
    </>
  )
}
export function VoucherPaper({
  info,
  hit,
  org,
  position,
  drill,
  save,
  actions,
  error,
}: {
  info: Info
  hit?: Hit
  org: string
  position: Position
  drill: (code: string, name: string, aux?: string) => void
  save: (note?: string, tag?: string) => void
  actions: (r: RecordRow, j: number) => Actions
  error: (s: string) => void
}) {
  const d = info.directory!,
    rows = info.rows!,
    prefs = useDisplay()
  const [extra, show] = useState(false),
    [all, expand] = useState<boolean | undefined>(),
    [folds, fold] = useState<string[]>([]),
    [edit, remark] = useState(false),
    [order, setOrder] = useState<string[]>([]),
    [drag, setDrag] = useState<{ from: number; to: number }>()
  const [menu, setMenu] = useState<{
    r: RecordRow
    x: number
    y: number
    k: string
  }>()
  const scroll = useRef<HTMLDivElement>(null)
  const tbody = useRef<HTMLTableSectionElement>(null)
  const stopDrag = useRef<() => void>(undefined)
  const account = useAccounts()
  const get = (r: RecordRow, k: string) => r[info.colKeys!.indexOf(k)] ?? ''
  const ordered = order.length
    ? [
        ...order
          .map((id) => rows.find((r) => r.rowId === id))
          .filter((r): r is RecordRow => Boolean(r)),
        ...rows.filter((r) => !order.includes(r.rowId!)),
      ]
    : rows
  const reordered = ordered.some((r, i) => r !== rows[i])
  const source = rows.find((r) => hit && r.markKey === hit.source)
  const expanded = all ?? rows.length <= 30
  const total = (key: string) =>
    rows.reduce((s, r) => s + units4(get(r, key)), 0n)
  const dr = total('dr'),
    cr = total('cr')
  useEffect(() => () => stopDrag.current?.(), [])
  function moveRow(from: number, to: number) {
    const target = to > from ? to - 1 : to
    if (target === from || target < 0 || target >= ordered.length) return
    const next = ordered.map((r) => r.rowId!)
    const [moved] = next.splice(from, 1)
    next.splice(target, 0, moved)
    setOrder(next.every((id, i) => id === rows[i].rowId) ? [] : next)
  }
  function startDrag(from: number, e: React.PointerEvent<HTMLTableRowElement>) {
    if (ordered.length <= 1 || e.button !== 0) return
    const target = e.target as HTMLElement
    if (target.closest('button, input, textarea, select, a')) return
    const fromGrip = Boolean(target.closest('.drag-grip'))
    if (fromGrip) e.preventDefault()
    const startX = e.clientX,
      startY = e.clientY
    let started = false,
      latestTo = from
    const cleanup = () => {
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onEnd)
      window.removeEventListener('pointercancel', onEnd)
      document.body.classList.remove('voucher-reordering')
      stopDrag.current = undefined
      setDrag(undefined)
    }
    const onMove = (ev: PointerEvent) => {
      const dx = ev.clientX - startX,
        dy = ev.clientY - startY
      if (!started) {
        const hit = fromGrip
          ? Math.abs(dy) >= 4 || Math.abs(dx) >= 4
          : Math.abs(dy) >= 6 && Math.abs(dy) >= Math.abs(dx) * 0.6
        if (!hit) return
        started = true
        window.getSelection()?.removeAllRanges()
        document.body.classList.add('voucher-reordering')
      }
      const box = scroll.current?.getBoundingClientRect()
      if (scroll.current && box) {
        if (ev.clientY < box.top + 36) scroll.current.scrollTop -= 14
        else if (ev.clientY > box.bottom - 36) scroll.current.scrollTop += 14
      }
      const trs = tbody.current?.querySelectorAll(':scope > tr')
      let to = ordered.length
      trs?.forEach((tr, i) => {
        if (to === ordered.length) {
          const r = tr.getBoundingClientRect()
          if (ev.clientY < r.top + r.height / 2) to = i
        }
      })
      latestTo = to
      setDrag({ from, to })
    }
    const onEnd = (ev: PointerEvent) => {
      cleanup()
      if (
        ev.type === 'pointerup' &&
        started &&
        latestTo !== from &&
        latestTo !== from + 1
      )
        moveRow(from, latestTo)
    }
    stopDrag.current?.()
    stopDrag.current = cleanup
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onEnd)
    window.addEventListener('pointercancel', onEnd)
  }
  function cell(value: string, Tag: 'td' | 'th' = 'td', field?: string) {
    const a = amount(value, prefs)
    return (
      <Tag
        data-key={field}
        title={a.title}
        className={'amount' + (a.red ? ' negative' : '')}
      >
        {a.text}
      </Tag>
    )
  }
  useLayoutEffect(() => {
    const el = scroll.current!
    if (position.top) el.scrollTop = position.top
    else el.querySelector('.source')?.scrollIntoView({ block: 'nearest' })
    el.scrollLeft = position.left
  }, [])
  const marked = get(rows[0], 'voucherMark') === '☑'
  const word = d.path.word
  const label = word ? word + '-' + d.current.no : d.current.no
  return (
    <section className="voucher-paper">
      <div className="paper-actions">
        <strong>{org}</strong>
        <label>
          <input type="checkbox" checked={marked} onChange={() => save()} />
          整张勾选
        </label>
        <AuditTag value={info.tag} change={(tag) => save(undefined, tag)} />
        <button title={info.remark} onClick={() => remark(true)}>
          审计备注
        </button>
        <button aria-pressed={extra} onClick={() => show(!extra)}>
          外币 / 数量
        </button>
        <button
          onClick={() => {
            expand(!expanded)
            fold([])
          }}
        >
          {expanded ? '收起全部辅助' : '展开全部辅助'}
        </button>
        {reordered && (
          <button onClick={() => setOrder([])}>恢复原序</button>
        )}
      </div>
      <h2>记账凭证</h2>
      <div className="paper-caption">
        <b className="digits">{label}</b>
        <span>
          日期 {get(rows[0], 'day')}　期间 {periodLabel(d.path.rawp)}
        </span>
        <span>
          附单据 未提供　{hit ? '命中 ' + hit.count + ' 行 · ' : ''}
          {rows.length} 条分录 · {prefs.金额单位}
        </span>
      </div>
      <div
        className="paper-lines"
        ref={scroll}
        onScroll={(e) => {
          position.top = e.currentTarget.scrollTop
          position.left = e.currentTarget.scrollLeft
        }}
      >
        <table>
          <colgroup>
            <col style={{ width: '21%' }} />
            <col style={{ width: '22%' }} />
            <col />
            {extra && (
              <>
                <col style={{ width: 85 }} />
                <col style={{ width: 100 }} />
                <col style={{ width: 130 }} />
              </>
            )}
            <col style={{ width: 'var(--money-col)' }} />
            <col style={{ width: 'var(--money-col)' }} />
          </colgroup>
          <thead>
            <tr>
              <th>摘要</th>
              <th>会计科目</th>
              <th>辅助核算</th>
              {extra && (
                <>
                  <th>数量</th>
                  <th>单价</th>
                  <th>原币及汇率</th>
                </>
              )}
              <th>借方金额</th>
              <th>贷方金额</th>
            </tr>
          </thead>
          <tbody ref={tbody}>
            {ordered.map((r, rowIndex) => {
              const code = get(r, 'code'),
                name = get(r, 'name'),
                id = r.rowId!,
                dims = displayParts(
                  r.auxiliary?.includes('\uE000')
                    ? r.auxiliary
                    : get(r, 'dims'),
                ).filter(Boolean)
              const visible =
                folds.includes(id) !==
                (expanded || (all === undefined && source === r))
              const dropActive =
                drag && drag.to !== drag.from && drag.to !== drag.from + 1
              const rowClass = [
                source === r || hit?.matches?.includes(r.markKey ?? '') ? 'source' : '',
                drag?.from === rowIndex ? 'dragging' : '',
                dropActive && drag.to === rowIndex ? 'drop-before' : '',
                dropActive &&
                rowIndex === ordered.length - 1 &&
                drag.to === ordered.length
                  ? 'drop-after'
                  : '',
              ]
                .filter(Boolean)
                .join(' ')
              return (
                <tr
                  key={id}
                  data-row-id={id}
                  className={rowClass}
                  onPointerDown={(e) => startDrag(rowIndex, e)}
                  onContextMenu={(e) => {
                    e.preventDefault()
                    setMenu({
                      r,
                      x: e.clientX,
                      y: e.clientY,
                      k:
                        (e.target as HTMLElement).closest('td')?.dataset.key ??
                        'memo',
                    })
                  }}
                >
                  <td data-key="memo">
                    <div className="memo-cell">
                      {ordered.length > 1 && (
                        <span
                          className="drag-grip"
                          role="button"
                          tabIndex={0}
                          aria-label="拖动调整分录顺序"
                          title="上下拖动整行调整分录顺序（仅当前查看有效，聚焦后可用上下方向键移动）"
                          onKeyDown={(e) => {
                            if (e.key === 'ArrowUp' && rowIndex > 0) {
                              e.preventDefault()
                              moveRow(rowIndex, rowIndex - 1)
                            } else if (
                              e.key === 'ArrowDown' &&
                              rowIndex < ordered.length - 1
                            ) {
                              e.preventDefault()
                              moveRow(rowIndex, rowIndex + 2)
                            }
                          }}
                        >
                          <svg
                            width="10"
                            height="14"
                            viewBox="0 0 10 14"
                            aria-hidden="true"
                          >
                            <circle cx="3" cy="3" r="1.2" />
                            <circle cx="7" cy="3" r="1.2" />
                            <circle cx="3" cy="7" r="1.2" />
                            <circle cx="7" cy="7" r="1.2" />
                            <circle cx="3" cy="11" r="1.2" />
                            <circle cx="7" cy="11" r="1.2" />
                          </svg>
                        </span>
                      )}
                      <span>{get(r, 'memo')}</span>
                    </div>
                  </td>
                  <td
                    className="voucher-account"
                    title={account.path(code, name)}
                    data-key="name"
                    tabIndex={0}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') drill(code, name)
                    }}
                    onDoubleClick={() => drill(code, name)}
                  >
                    <span className="digits">{code}</span>　
                    {account.name(code, name)}
                  </td>
                  <td data-key="dims">
                    {dims.length > 0 && (
                      <>
                        <button
                          aria-label="切换本行辅助"
                          className="branch-toggle"
                          onClick={() =>
                            fold(
                              folds.includes(id)
                                ? folds.filter((k) => k !== id)
                                : [...folds, id],
                            )
                          }
                        >
                          {visible ? '−' : '+'}
                        </button>
                        {visible ? (
                          <div className="voucher-dims">
                            {dims.map((x, i) => (
                              <div
                                className="dimension"
                                key={i}
                                onDoubleClick={() => drill(code, name, x)}
                              >
                                {dimText(x).replace(':', '　')}
                              </div>
                            ))}
                          </div>
                        ) : (
                          <span>{dims.length} 项辅助</span>
                        )}
                      </>
                    )}
                  </td>
                  {extra && (
                    <>
                      <td data-key="qty" className="digits">
                        {get(r, 'qty')} {get(r, 'unit')}
                      </td>
                      <td data-key="price" className="digits">
                        {get(r, 'price')}
                      </td>
                      <td data-key="fx" className="digits">
                        {get(r, 'fx')}
                      </td>
                    </>
                  )}
                  {cell(get(r, 'dr'), 'td', 'dr')}
                  {cell(get(r, 'cr'), 'td', 'cr')}
                </tr>
              )
            })}
          </tbody>
          <tfoot>
            <tr>
              <th
                colSpan={extra ? 6 : 3}
                className={dr === cr ? '' : 'negative'}
              >
                {dr === cr
                  ? '合计 · 借贷平衡'
                  : '借贷不平，差额 ' + amount(decimal4(dr - cr), prefs).text}
              </th>
              {cell(decimal4(dr), 'th')}
              {cell(decimal4(cr), 'th')}
            </tr>
          </tfoot>
        </table>
      </div>
      <div className="uppercase" title={info.remark}>
        {dr === cr
          ? '人民币（大写）　' + uppercase(decimal4(dr))
          : '借贷不平，暂不生成大写'}
        {info.remark && <span>审计备注　{info.remark}</span>}
      </div>
      {edit && (
        <Drawer title="审计备注" close={() => remark(false)}>
          <form
            className="remark"
            onSubmit={(e) => {
              e.preventDefault()
              save(String(new FormData(e.currentTarget).get('note')))
              remark(false)
            }}
          >
            <textarea
              aria-label="凭证备注"
              name="note"
              defaultValue={info.remark}
            />
            <button className="primary">保存并勾选</button>
          </form>
        </Drawer>
      )}
      {menu && (
        <ContextMenu
          {...actions(menu.r, info.colKeys!.indexOf(menu.k))}
          x={menu.x}
          y={menu.y}
          close={() => setMenu(undefined)}
          copy={(kind) =>
            void writeTable(
              kind === 'cell'
                ? [[get(menu.r, menu.k)]]
                : kind === 'headers'
                  ? [info.cols, menu.r]
                  : [menu.r],
            ).catch((e) => error(String(e)))
          }
        />
      )}
    </section>
  )
}
