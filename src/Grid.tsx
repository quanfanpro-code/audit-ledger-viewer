import { useDisplay, density, monetary } from './偏好'
import { ContextMenu, type Actions } from './components/ContextMenu'
import { amount, useAccounts } from './format'
import { memo, useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { PointerEvent as Pointer, CSSProperties } from 'react'
import { invoke } from '@tauri-apps/api/core'
import {
  columns as demoColumns,
  writeTable,
  bounds,
  type Rect,
  type Sort,
} from './ledger'

type CarrySource = { label: string; src: string; line: string }
export type RecordRow = string[] & {
  ancestors?: string[]
  originalSides?: string[]
  sourceLines?: number[]
  raw?: RecordRow
  index?: number
  hasChildren?: boolean
  hasAux?: boolean
  auxDims?: string[]
  carryDiffs?: {
    year: number
    prevEnd: string
    nextOpen: string
    diff: string
    prevSource: CarrySource
    nextSource: CarrySource
  }[]
  auxiliary?: string
  auxKeys?: string[]
  auxPeriodKeys?: [number, string][]
  rowId?: string
  rowKind?: string
  markKey?: string
  voucherKey?: string
  sourceId?: string
  tag?: string
  note?: string
}
export type Total = {
  label: React.ReactNode
  values: Record<string, string | number | undefined>
}
export type Position = { top: number; left: number }
export type LiveGrid = {
  rows?: RecordRow[]
  compact?: boolean
  compare?: boolean
  widths?: Record<string, number>
  render?: (r: RecordRow, field: string) => React.ReactNode
  columns: string[]
  colKeys?: string[]
  totals: Total[]
  actions: (row: RecordRow, col: number) => Actions
  load: (start: number) => Promise<RecordRow[]>
  open: (row: string[], col: number) => void
  toggle: (row: string[], col: number) => void
  position: Position
  title: string
}
type Props = {
  live?: LiveGrid
  epoch: number
  count: number
  rects: Rect[]
  setRects: (r: Rect[]) => void
  sort: Sort
  onSort: (s: Sort) => void
  copy: (headers: boolean) => void
  error: (s: string) => void
  zoom: number
}
const PAGE = 512,
  HEADER = 30,
  GUTTER = 68
const widths = [104, 62, 110, 184, 104, 224, 130, 130, 116, 116]
const clamp = (n: number, max: number) => Math.min(max, Math.max(0, n))

const Row = memo(function Row({
  i,
  data,
  rects,
  columns,
  fields,
  reading,
  render,
}: {
  render?: LiveGrid['render']
  columns: string[]
  i: number
  fields: string[]
  reading: boolean
  data?: RecordRow
  rects: Rect[]
}) {
  const p = useDisplay()
  const account = useAccounts()
  return (
    <div
      className={reading ? 'row reading' : 'row'}
      role="row"
      data-row={i}
      data-row-id={data?.rowId}
      data-row-kind={data?.rowKind}
    >
      <span className="num" data-col={-1}>
        {i + 1}
      </span>
      {columns.map((name, j) => {
        const raw = data?.[j]
        const combined = fields[j] === 'account'
        const code = combined
          ? raw?.split(' ', 1)[0]
          : fields[j] === 'name'
            ? data?.[fields.indexOf('code')]
            : undefined
        const subject =
          code && raw && (!data?.raw || data.index != null)
            ? combined
              ? raw.slice(code.length + 1)
              : raw
            : undefined
        const label =
          code && subject
            ? combined
              ? account.label(code, subject)
              : account.name(code, subject)
            : undefined
        const money =
          raw !== undefined && monetary.test(name)
            ? amount(
                raw,
                p,
                /余额$/.test(name) &&
                  (data?.[
                    fields.indexOf(fields[j] === 'opening' ? 'openDir' : 'dir')
                  ] === '贷' ||
                    (!fields.includes('openDir') &&
                      ['opening', 'closing'].includes(fields[j]))),
              )
            : undefined
        const evidence = data?.raw ?? data
        const sides = evidence?.originalSides
        const details = [
          code && subject ? account.path(code, subject) : (money?.title ?? raw),
          ...(sides && (subject || fields[j] === 'opening' || fields[j] === 'closing')
            ? [`原表期初借 ${sides[0]}，贷 ${sides[1]}\n发生额借 ${sides[2]}，贷 ${sides[3]}\n原表期末借 ${sides[4]}，贷 ${sides[5]}`]
            : []),
          ...(evidence?.sourceLines?.length && (subject || fields[j] === 'dims')
            ? ['来源行号 ' + evidence.sourceLines.join('、')]
            : []),
        ]
        const marked = rects.some(
          ([a, b, c, d]) => a <= i && i <= c && b <= j && j <= d,
        )
        return (
          <span
            key={fields[j]}
            role="gridcell"
            aria-selected={marked}
            data-col={j}
            data-field={fields[j]}
            className={
              money
                ? 'amount' +
                  (money.red ? ' negative' : '') +
                  (money.text === '—' ? ' zero' : '')
                : /编码|字号|日期|期间|数量|单价|行号/.test(name)
                  ? 'digits'
                  : /方向/.test(name)
                    ? 'direction'
                    : ''
            }
            title={details.filter(Boolean).join('\n') || undefined}
          >
            {(data && render?.(data, fields[j])) ??
              money?.text ??
              label ??
              raw ??
              '…'}
          </span>
        )
      })}
    </div>
  )
})

export function Grid({
  epoch,
  count,
  rects,
  setRects,
  sort,
  onSort,
  copy,
  error,
  zoom,
  live,
}: Props) {
  const prefs = useDisplay()
  const gutter = live?.compact ? 0 : GUTTER
  const columns = live?.columns ?? demoColumns
  const lastCol = columns.length - 1
  const storeKey = '列宽' + (live?.title ?? '')
  const box = useRef<HTMLDivElement>(null)

  const fields = live?.colKeys ?? columns
  const totals = live?.totals ?? []
  const footerH = totals.length * 30
  const [context, menu] = useState<{
    x: number
    y: number
    row: RecordRow
    j: number
  }>()
  const [widthMap, setMap] = useState<Record<string, number>>(() => {
    try {
      const data = JSON.parse(localStorage.getItem(storeKey) ?? '{}')
      if (Array.isArray(data))
        return data.length === fields.length
          ? Object.fromEntries(fields.map((k, i) => [k, data[i]]))
          : {}
      return data ?? {}
    } catch {
      return {}
    }
  })
  const [moneyWidths, setMoneyWidths] = useState<Record<string, number>>({})
  const minimum = (j: number) =>
    monetary.test(columns[j])
      ? Math.max(
          moneyWidths[fields[j]] || 0,
          124,
          Math.ceil(
            (+prefs.字号 * zoom +
              (prefs.数字字体 === 'Times New Roman' ? 2 : 0)) *
              8.4,
          ),
        )
      : fields[j] === 'entryMark'
        ? 44
        : 58
  const w = columns.map((s, j) => {
    if (live?.compare && fields[0] === 'code' && j < 2) return j ? 150 : 94
    const n = widthMap[fields[j]]
    const fallback = !live
      ? widths[j]
      : /^(分录|整张|级次|单位)$|方向/.test(s)
        ? 60
        : /结果与差异|余额来源|来源文件/.test(s)
          ? 220
          : /摘要|辅助项目/.test(s)
            ? 150
            : j < 4
              ? 104
              : 124
    return Math.max(
      minimum(j),
      Number.isFinite(n) && n <= 1200
        ? n
        : (live?.widths?.[fields[j]] ?? fallback),
    )
  })
  function setWidth(j: number, n: number) {
    const size = Math.max(minimum(j), Math.min(1200, Math.ceil(n)))
    setMap((old) => ({ ...old, [fields[j]]: size }))
  }
  useEffect(() => {
    try {
      localStorage.setItem(storeKey, JSON.stringify(widthMap))
    } catch {}
  }, [widthMap, storeKey])
  function fit(j: number) {
    const ctx = document.createElement('canvas').getContext('2d')!
    let width = 0
    for (const cell of box.current!.querySelectorAll<HTMLElement>(
      '[data-field]',
    )) {
      if (cell.dataset.field !== fields[j]) continue
      const el = cell.querySelector('button') ?? cell
      ctx.font = getComputedStyle(el).font
      width = Math.max(width, ctx.measureText(el.textContent ?? '').width + 26)
    }
    setWidth(j, width)
  }
  const [height, setHeight] = useState(480)
  const [top, setTop] = useState(live?.position.top ?? 0)
  const [cache, setCache] = useState(new Map<number, RecordRow[]>())
  const pending = useRef(new Set<number>())
  const selected = rects.at(-1)
  const anchor = useRef(selected ? [selected[0], selected[1]] : [0, 0])
  const cursor = useRef([...anchor.current])
  const [reading, read] = useState<number | undefined>(
    selected && selected[0] === selected[2] ? selected[0] : undefined,
  )
  const [extra, measure] = useState(0)
  const bodyH = height - HEADER - footerH
  const rowAt = (i: number) =>
    live?.rows ? live.rows[i] : cache.get(Math.floor(i / PAGE))?.[i % PAGE]
  const drag = useRef<{
    x: number
    y: number
    prior: Rect[]
    row: boolean
    frame: number
    tick: () => void
  } | null>(null)
  const rowH = Math.round(density[prefs.行高密度] * zoom)
  const visible = Math.max(1, Math.floor(bodyH / rowH))
  // 只允许一行展开。末屏额外滚动空间取决于展开行，不逐行维护高度数组。
  const last = Math.max(0, count - visible)
  const endExtra =
    reading !== undefined && reading >= last
      ? Math.min(reading - last, Math.ceil(extra / rowH))
      : 0
  const limit = last + endExtra
  // 浏览器对元素高度有限制。滚动条映射到行号，滚轮、键盘和拖选均按真实行移动。
  const range = Math.min(12000000, limit * rowH)
  const first = Math.min(top, limit)
  const page = Math.floor(first / PAGE)
  // 并排时先露出借贷金额，退出后回到原横向位置，不改列序和选区。
  useLayoutEffect(() => {
    if (!live || !box.current) return
    const dr = fields.indexOf('dr')
    box.current.scrollLeft =
      live.compare && dr >= 2
        ? w.slice(2, dr).reduce((a, b) => a + b, 0)
        : live.position.left
  }, [live?.compare])
  const jump = (i: number) => {
    if (!box.current) return
    const n = clamp(i, limit)
    box.current.scrollTop = limit ? Math.round((n * range) / limit) : 0
    setTop(n)
    if (live) live.position.top = n
  }
  useLayoutEffect(() => {
    const el = box.current!

    const resize = () => {
      if (el.clientHeight) {
        setHeight(el.clientHeight)
        el.style.setProperty(
          '--pane-width',
          Math.max(0, el.clientWidth - 24) + 'px',
        )
      }
    }
    if (live?.rows) resize()
    const observer = new ResizeObserver(resize)
    observer.observe(el)
    return () => observer.disconnect()
  }, [])
  useLayoutEffect(() => {
    const el = box.current!
    // 用实际字体测得金额的最小列宽，只在数值溢出时扩宽。
    const grow: Record<string, number> = {}
    for (const cell of el.querySelectorAll<HTMLElement>(
      '.amount[data-field]',
    )) {
      if (cell.scrollWidth > cell.clientWidth) {
        const field = cell.dataset.field!
        grow[field] = Math.max(grow[field] || 0, cell.scrollWidth + 3)
      }
    }
    if (Object.keys(grow).length) setMoneyWidths((old) => ({ ...old, ...grow }))
    const expanded = el.querySelector<HTMLElement>('.reading')
    measure(expanded ? Math.max(0, expanded.offsetHeight - rowH) : 0)
  }, [reading, cache, widthMap, rowH, prefs, first])
  useLayoutEffect(() => {
    jump(first)
  }, [height, zoom, limit])
  useEffect(() => {
    const el = box.current!
    function wheel(e: WheelEvent) {
      if (
        e.ctrlKey ||
        e.shiftKey ||
        Math.abs(e.deltaX) > Math.abs(e.deltaY) ||
        !e.deltaY
      )
        return
      e.preventDefault()
      const step =
        e.deltaMode === 0
          ? Math.max(1, Math.round(Math.abs(e.deltaY) / rowH))
          : 3
      jump(
        Math.round((el.scrollTop * limit) / (range || 1)) +
          Math.sign(e.deltaY) * step,
      )
    }
    el.addEventListener('wheel', wheel, { passive: false })
    return () => el.removeEventListener('wheel', wheel)
  }, [limit, range, rowH])
  useEffect(() => {
    // 余额表收展前已取齐行，直接显示，避免重建表格后再等一帧。
    if (live?.rows) return
    let active = true
    for (const p of [page, page + 1, page - 1]) {
      if (p < 0 || p * PAGE >= count || cache.has(p) || pending.current.has(p))
        continue
      pending.current.add(p)
      const request = live
        ? live.load(p * PAGE)
        : invoke<string[][]>('page', { epoch, start: p * PAGE, limit: PAGE })
      request
        .then((rows) => {
          if (!active) return

          setCache((old) => {
            const next = new Map(old)
            next.set(p, rows)
            for (const key of next.keys())
              if (Math.abs(key - page) > 2) next.delete(key)
            return next
          })
        })
        .catch((e) => {
          if (active) error(String(e))
        })
        .finally(() => pending.current.delete(p))
    }
    return () => {
      active = false
      pending.current.clear()
    }
  }, [epoch, page, count, live?.rows])
  useEffect(
    () => () => {
      if (drag.current) cancelAnimationFrame(drag.current.frame)
    },
    [],
  )

  const before = useRef<Rect[]>([])
  const lastDown = useRef({ x: -1, y: -1, t: 0 })
  function hit(x: number, y: number) {
    const cell = document
      .elementFromPoint(x, y)
      ?.closest<HTMLElement>('[data-col]')
    const i = Number(cell?.parentElement?.dataset.row),
      j = Number(cell?.dataset.col)
    const row = rowAt(i)
    return { row, j, i }
  }
  function start(e: Pointer<HTMLDivElement>) {
    if ((e.target as HTMLElement).closest('button,select,input')) return
    if (e.button !== 0 || !count) return
    const cell = (e.target as HTMLElement).closest<HTMLElement>('[data-col]')
    const row = cell?.parentElement?.dataset.row
    if (row == null) return
    if (live) {
      const { row: data, j } = hit(e.clientX, e.clientY)
      if (
        data &&
        ['entryMark', 'voucherMark', '分录', '整张'].includes(fields[j])
      ) {
        live.toggle(data, j)
        return
      }
      const pre = lastDown.current
      if (
        e.timeStamp - pre.t > 550 ||
        Math.abs(pre.x - e.clientX) > 4 ||
        Math.abs(pre.y - e.clientY) > 4
      )
        before.current = rects
      lastDown.current = { x: e.clientX, y: e.clientY, t: e.timeStamp }
    }
    e.preventDefault()
    const el = box.current!
    el.focus({ preventScroll: true })
    el.setPointerCapture(e.pointerId)
    const i = Number(row),
      j = Number(cell!.dataset.col)
    if (!e.shiftKey) anchor.current = [i, Math.max(j, 0)]
    cursor.current = [i, Math.max(j, 0)]
    const [a, b] = anchor.current
    if (e.ctrlKey && rects.length >= 256)
      return error('已选 256 个区域，请分批选择')
    const prior = e.ctrlKey ? rects : []
    setRects([...prior, bounds(a, j < 0 ? 0 : b, i, j < 0 ? lastCol : j)])
    const startX = e.clientX,
      startY = e.clientY
    const d = { x: e.clientX, y: e.clientY, prior, row: j < 0, frame: 0, tick }
    drag.current = d
    let previous = ''
    function tick() {
      if (drag.current !== d) return
      if (Math.abs(d.x - startX) < 3 && Math.abs(d.y - startY) < 3) {
        d.frame = requestAnimationFrame(tick)
        return
      }
      const r = el.getBoundingClientRect()
      const y = d.y - r.top - HEADER,
        x = d.x - r.left
      const step = y < 0 ? -1 : y >= bodyH ? 1 : 0
      let line = Math.round((el.scrollTop * limit) / (range || 1))
      if (step) {
        line = clamp(line + step, limit)
        jump(line)
      }
      if (!d.row && x >= el.clientWidth - 10) el.scrollLeft += 14
      if (!d.row && x < 0) el.scrollLeft -= 14
      const cell = hit(
        Math.max(r.left + 1, Math.min(d.x, r.right - 15)),
        r.top + HEADER + clamp(y, bodyH - 2),
      )
      const end = Number.isFinite(cell.i)
        ? cell.i
        : clamp(line + clamp(Math.floor(y / rowH), visible - 1), count - 1)
      let px = x - gutter
      if (px >= w[0] + w[1]) px += el.scrollLeft
      let col = 0
      while (col < lastCol && px >= w[col]) px -= w[col++]
      if (!step && cell.j >= 0) col = cell.j
      cursor.current = [end, col]
      const key = end + ',' + col
      if (key !== previous) {
        setRects([
          ...prior,
          bounds(a, d.row ? 0 : b, end, d.row ? lastCol : col),
        ])
        previous = key
      }
      d.frame = requestAnimationFrame(tick)
    }
    d.frame = requestAnimationFrame(tick)
  }
  function stop() {
    if (drag.current) cancelAnimationFrame(drag.current.frame)
    drag.current = null
  }
  function resize(e: Pointer, j: number) {
    e.stopPropagation()
    const start = e.clientX,
      initial = w[j]
    const move = (ev: PointerEvent) => setWidth(j, initial + ev.clientX - start)
    const end = () => {
      window.removeEventListener('pointermove', move)
      window.removeEventListener('pointerup', end)
      window.removeEventListener('pointercancel', end)
      window.removeEventListener('blur', end)
    }
    window.addEventListener('blur', end)
    window.addEventListener('pointermove', move)
    window.addEventListener('pointerup', end)
    window.addEventListener('pointercancel', end)
  }

  function closeMenu() {
    menu(undefined)
    box.current?.focus({ preventScroll: true })
  }
  function move(i: number, j: number, extend: boolean) {
    if (!count) return
    i = clamp(i, count - 1)
    j = clamp(j, lastCol)
    if (!extend) anchor.current = [i, j]
    cursor.current = [i, j]
    const [a, b] = anchor.current
    setRects([bounds(a, b, i, j)])
    read(extend ? undefined : i)
    if (i < first) jump(i)
    else if (i >= first + visible) jump(i - visible + 1)
    const el = box.current!
    if (j < 2) return
    const x = w.slice(0, j).reduce((a, b) => a + b, gutter)
    const fixed = gutter + w[0] + w[1]
    if (x < el.scrollLeft + fixed) el.scrollLeft = x - fixed
    else if (x + w[j] > el.scrollLeft + el.clientWidth)
      el.scrollLeft = x + w[j] - el.clientWidth
  }
  const style = {
    '--status-width':
      gutter +
      w
        .slice(0, fields.includes('dr') ? fields.indexOf('dr') : 6)
        .reduce((a, b) => a + b, 0) -
      24 +
      'px',
    '--size-base': +prefs.字号 * zoom + 'px',
    '--cols': [gutter, ...w].map((n) => n + 'px').join(' '),
    '--freeze': gutter + w[0] + 'px',
    '--rh': rowH + 'px',
    fontSize: +prefs.字号 * zoom,
  } as CSSProperties
  return (
    <div
      ref={box}
      tabIndex={0}
      role="grid"
      aria-label={live?.title ?? '序时账'}
      onContextMenu={(e) => {
        const { row, j, i } = hit(e.clientX, e.clientY)
        if (!row || j < 0) return
        e.preventDefault()
        if (
          !rects.some(([a, b, c, d]) => i >= a && i <= c && j >= b && j <= d)
        ) {
          cursor.current = anchor.current = [i, j]
          setRects([[i, j, i, j]])
        }
        menu({ x: e.clientX, y: e.clientY, row, j })
      }}
      onDoubleClick={(e) => {
        if (!live || (e.target as HTMLElement).closest('button,select,input'))
          return
        const { row, j, i } = hit(e.clientX, e.clientY)
        if (row && j >= 0) {
          if (
            before.current.some(
              ([a, b, c, d]) => a !== c || b !== d || (a === i && b === j),
            )
          )
            setRects(before.current)
          live.open(row, j)
        }
      }}
      aria-rowcount={count}
      className={live?.compact ? 'grid compact-grid' : 'grid'}
      data-first={first}
      style={style}
      onScroll={(e) => {
        if (e.currentTarget.clientHeight) {
          const top = Math.round(
            (e.currentTarget.scrollTop * limit) / (range || 1),
          )
          e.currentTarget.style.setProperty(
            '--scroll-x',
            e.currentTarget.scrollLeft + 'px',
          )
          setTop(top)
          if (live) {
            live.position.top = top
            if (!live.compare) live.position.left = e.currentTarget.scrollLeft
          }
        }
      }}
      onPointerDown={start}
      onPointerMove={(e) => {
        if (drag.current) {
          drag.current.x = e.clientX
          drag.current.y = e.clientY
        }
      }}
      onLostPointerCapture={stop}
      onPointerUp={(e) => {
        const d = drag.current
        if (!d) return
        cancelAnimationFrame(d.frame)
        d.x = e.clientX
        d.y = e.clientY
        d.tick()
        read(
          cursor.current[0] === anchor.current[0] &&
            cursor.current[1] === anchor.current[1]
            ? cursor.current[0]
            : undefined,
        )
        stop()
      }}
      onPointerCancel={stop}
      onKeyDown={(e) => {
        if (
          context ||
          e.altKey ||
          (e.target as HTMLElement).closest('button,select,input')
        )
          return
        const k = e.key.toLowerCase()
        const [i, j] = cursor.current
        const data = rowAt(i)
        if ((k === 'enter' || k === ' ') && selected && data && live) {
          e.preventDefault()
          if (k === 'enter') live.open(data, j)
          else live.actions(data, j).mark?.()
          return
        }
        if (k.startsWith('arrow')) {
          e.preventDefault()
          const step = e.ctrlKey ? Math.max(count, columns.length) : 1
          move(
            i + (k === 'arrowup' ? -step : k === 'arrowdown' ? step : 0),
            j + (k === 'arrowleft' ? -step : k === 'arrowright' ? step : 0),
            e.shiftKey,
          )
          return
        }
        if (e.ctrlKey && k === 'a') {
          read(undefined)
          e.preventDefault()
          if (count) setRects([[0, 0, count - 1, lastCol]])
        }
        if (e.ctrlKey && k === 'c') {
          e.preventDefault()
          copy(e.shiftKey)
        }
        if (k === 'escape') {
          setRects([])
          read(undefined)
        }
        const dest: Record<string, number> = {
          home: 0,
          end: limit,
          pageup: first - visible,
          pagedown: first + visible,
        }
        if (k in dest) {
          e.preventDefault()
          jump(dest[k])
        }
      }}
    >
      <div
        style={{
          width: gutter + w.reduce((a, b) => a + b, 0),
          height: range + height,
        }}
      >
        <div className="window" style={{ height }}>
          <div className="row header" role="row">
            <button
              onClick={() => {
                if (count) setRects([[0, 0, count - 1, lastCol]])
                box.current?.focus()
              }}
            >
              行号
            </button>
            {columns.map((name, j) => {
              const idx = sort.findIndex((s) => s[0] === j)
              return (
                <div key={fields[j]} role="columnheader" data-field={fields[j]}>
                  <button
                    title={
                      prefs.操作提示 === '开启'
                        ? '单击依次升序、降序、取消，Ctrl 选择整列'
                        : undefined
                    }
                    onClick={(e) => {
                      if (e.ctrlKey) {
                        if (rects.length >= 256)
                          return error('已选 256 个区域，请分批选择')
                        if (count) setRects([...rects, [0, j, count - 1, j]])
                        box.current?.focus()
                        return
                      }
                      const s: Sort = [...sort]
                      if (idx < 0) s.push([j, false])
                      else if (!sort[idx][1]) s[idx] = [j, true]
                      else s.splice(idx, 1)
                      onSort(s)
                    }}
                  >
                    {name}
                    {idx >= 0 && (
                      <em className="sortmark">
                        {(sort[idx][1] ? '↓' : '↑') + (idx + 1)}
                      </em>
                    )}
                  </button>
                  <i
                    onPointerDown={(e) => resize(e, j)}
                    onDoubleClick={(e) => {
                      e.stopPropagation()
                      fit(j)
                    }}
                    title="拖动调整列宽，双击自适应"
                  />
                </div>
              )
            })}
          </div>
          {Array.from(
            { length: Math.min(visible + 2, count - first) },
            (_, n) => {
              const i = n + first
              return (
                <Row
                  key={(rowAt(i)?.rowId ?? '') + ':' + i}
                  fields={fields}
                  reading={reading === i}
                  i={i}
                  columns={columns}
                  rects={rects}
                  data={rowAt(i)}
                  render={live?.render}
                />
              )
            },
          )}

          {totals.length > 0 && (
            <div className="totals">
              {totals.map(({ label, values }, i) => (
                <div className="row" role="row" key={i}>
                  <div className="total-label">{label}</div>
                  {fields.slice(2).map((key) => {
                    const raw = values[key]
                    const value =
                      raw == null
                        ? undefined
                        : ['dir', 'openDir'].includes(key)
                          ? { text: raw, title: '方向', red: false }
                          : amount(
                              raw,
                              prefs,
                              ['opening', 'closing'].includes(key),
                            )
                    return (
                      <span
                        key={key}
                        data-field={key}
                        title={value?.title}
                        className={'amount' + (value?.red ? ' negative' : '')}
                      >
                        {value?.text}
                      </span>
                    )
                  })}
                </div>
              ))}
            </div>
          )}
          {context && (
            <ContextMenu
              {...live?.actions(context.row, context.j)}
              x={context.x}
              y={context.y}
              close={closeMenu}
              copy={(type) => {
                if (type === 'headers') copy(true)
                else
                  void writeTable([
                    type === 'cell'
                      ? [context.row[context.j]]
                      : context.row.slice(0, columns.length),
                  ]).catch((e) => error(String(e)))
              }}
            />
          )}
          {!count && (
            <p className="none">
              {live?.title === '凭证查阅'
                ? '请输入凭证号，或从账簿双击凭证字号。'
                : '当前范围没有记录，请核对筛选条件。'}
            </p>
          )}
        </div>
      </div>
    </div>
  )
}
