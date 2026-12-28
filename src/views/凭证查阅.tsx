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

export type Hit = { v: string; source: string; count: number }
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
    [edit, remark] = useState(false)
  const [menu, setMenu] = useState<{
    r: RecordRow
    x: number
    y: number
    k: string
  }>()
  const scroll = useRef<HTMLDivElement>(null)
  const account = useAccounts()
  const get = (r: RecordRow, k: string) => r[info.colKeys!.indexOf(k)] ?? ''
  const source = rows.find((r) => hit && r.markKey === hit.source)
  const expanded = all ?? rows.length <= 30
  const total = (key: string) =>
    rows.reduce((s, r) => s + units4(get(r, key)), 0n)
  const dr = total('dr'),
    cr = total('cr')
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
          <tbody>
            {rows.map((r) => {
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
              return (
                <tr
                  key={id}
                  className={source === r ? 'source' : ''}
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
                  <td data-key="memo">{get(r, 'memo')}</td>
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
