import { useDisplay, amountText, monetary } from './偏好'
import { memo, useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { PointerEvent as Pointer, CSSProperties } from 'react'
import { invoke } from '@tauri-apps/api/core'
import {
  columns as demoColumns,
  display,
  bounds,
  type Rect,
  type Sort,
} from './ledger'

export type Position = { top: number; left: number }
export type LiveGrid = {
  columns: string[]
  load: (start: number) => Promise<string[][]>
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
  copy: () => void
  error: (s: string) => void
  zoom: number
}
const PAGE = 512,
  HEADER = 36,
  GUTTER = 68
const widths = [104, 62, 110, 184, 104, 224, 130, 130, 116, 116]
const clamp = (n: number, max: number) => Math.min(max, Math.max(0, n))

const Row = memo(function Row({
  i,
  data,
  rects,
  columns,
}: {
  columns: string[]
  i: number
  data?: string[]
  rects: Rect[]
}) {
  const p = useDisplay()
  return (
    <div className="row" role="row" data-row={i}>
      <span className="num" data-col={-1}>
        {i + 1}
      </span>
      {columns.map((_, j) => {
        const marked = rects.some(
          ([a, b, c, d]) => a <= i && i <= c && b <= j && j <= d,
        )
        return (
          <span
            key={j}
            role="gridcell"
            aria-selected={marked}
            data-col={j}
            title={data?.[j]}
          >
            {data && monetary.test(columns[j])
              ? amountText(data[j] ?? '', p)
              : (data?.[j] ?? '…')}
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
  const columns = live?.columns ?? demoColumns
  const lastCol = columns.length - 1
  const storeKey = '列宽' + (live?.title ?? '')
  const box = useRef<HTMLDivElement>(null)
  const [w, setW] = useState<number[]>(() => {
    try {
      const saved = JSON.parse(localStorage.getItem(storeKey) ?? 'null')
      if (
        Array.isArray(saved) &&
        saved.length === columns.length &&
        saved.every((v) => Number.isFinite(v) && v >= 58 && v <= 600)
      )
        return saved as number[]
    } catch {}
    return live
      ? columns.map((s, i) =>
          ['分录', '整张', '级次', '方向', '单位'].includes(s)
            ? 60
            : ['结果与差异', '余额来源', '来源文件'].includes(s)
              ? 220
              : ['摘要', '辅助项目'].includes(s)
                ? 150
                : i < 4
                  ? 104
                  : 124,
        )
      : widths
  })
  useEffect(() => {
    try {
      localStorage.setItem(storeKey, JSON.stringify(w))
    } catch {}
  }, [w, storeKey])
  const [height, setHeight] = useState(480)
  const [top, setTop] = useState(live?.position.top ?? 0)
  const [cache, setCache] = useState(new Map<number, string[][]>())
  const pending = useRef(new Set<number>())
  const anchor = useRef([0, 0])
  const drag = useRef<{
    x: number
    y: number
    prior: Rect[]
    row: boolean
    frame: number
    tick: () => void
  } | null>(null)
  const rowH = Math.round(30 * zoom)
  const visible = Math.max(1, Math.floor((height - HEADER) / rowH))
  const last = Math.max(0, count - visible)
  // 浏览器对元素高度有限制。滚动条映射到行号，滚轮、键盘和拖选均按真实行移动。
  const range = Math.min(12000000, last * rowH)
  const first = Math.min(top, last)
  const page = Math.floor(first / PAGE)
  const jump = (i: number) => {
    if (!box.current) return
    const n = clamp(i, last)
    box.current.scrollTop = last ? Math.round((n * range) / last) : 0
    setTop(n)
    if (live) live.position.top = n
  }
  useLayoutEffect(() => {
    const el = box.current!
    if (live) el.scrollLeft = live.position.left
    const observer = new ResizeObserver(() => {
      if (el.clientHeight) setHeight(el.clientHeight)
    })
    observer.observe(el)
    return () => observer.disconnect()
  }, [])
  useLayoutEffect(() => {
    jump(first)
  }, [height, zoom])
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
        Math.round((el.scrollTop * last) / (range || 1)) +
          Math.sign(e.deltaY) * step,
      )
    }
    el.addEventListener('wheel', wheel, { passive: false })
    return () => el.removeEventListener('wheel', wheel)
  }, [last, range, rowH])
  useEffect(() => {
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
          const values = live ? rows : rows.map((row) => row.map(display))
          setCache((old) => {
            const next = new Map(old)
            next.set(p, values)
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
  }, [epoch, page, count])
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
    const row = cache.get(Math.floor(i / PAGE))?.[i % PAGE]
    return { row, j }
  }
  function start(e: Pointer<HTMLDivElement>) {
    if (e.button !== 0 || !count) return
    const cell = (e.target as HTMLElement).closest<HTMLElement>('[data-col]')
    const row = cell?.parentElement?.dataset.row
    if (row == null) return
    if (live) {
      const { row: data, j } = hit(e.clientX, e.clientY)
      if (data && ['分录', '整张'].includes(columns[j])) {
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
    const [a, b] = anchor.current
    if (e.ctrlKey && rects.length >= 256)
      return error('已选 256 个区域，请分批选择')
    const prior = e.ctrlKey ? rects : []
    setRects([...prior, bounds(a, j < 0 ? 0 : b, i, j < 0 ? lastCol : j)])
    const d = { x: e.clientX, y: e.clientY, prior, row: j < 0, frame: 0, tick }
    drag.current = d
    let previous = ''
    function tick() {
      if (drag.current !== d) return
      const r = el.getBoundingClientRect()
      const y = d.y - r.top - HEADER,
        x = d.x - r.left
      const step = y < 0 ? -1 : y >= el.clientHeight - HEADER ? 1 : 0
      let line = Math.round((el.scrollTop * last) / (range || 1))
      if (step) {
        line = clamp(line + step, last)
        jump(line)
      }
      if (!d.row && x >= el.clientWidth - 10) el.scrollLeft += 14
      if (!d.row && x < 0) el.scrollLeft -= 14
      const end = clamp(
        line + clamp(Math.floor(y / rowH), visible - 1),
        count - 1,
      )
      let px = x - GUTTER
      if (px >= w[0] + w[1]) px += el.scrollLeft
      let col = 0
      while (col < lastCol && px >= w[col]) px -= w[col++]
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
    const move = (ev: PointerEvent) =>
      setW((old) =>
        old.map((v, c) =>
          c === j
            ? Math.max(58, Math.min(initial + ev.clientX - start, 600))
            : v,
        ),
      )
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
  const style = {
    '--cols': [GUTTER, ...w].map((n) => n + 'px').join(' '),
    '--freeze': GUTTER + w[0] + 'px',
    '--rh': rowH + 'px',
    fontSize: +prefs.字号 * zoom,
  } as CSSProperties
  return (
    <div
      ref={box}
      tabIndex={0}
      role="grid"
      aria-label={live?.title ?? '序时账'}
      onDoubleClick={(e) => {
        if (!live) return
        const { row, j } = hit(e.clientX, e.clientY)
        if (row && j >= 0) {
          if (before.current.length) setRects(before.current)
          live.open(row, j)
        }
      }}
      aria-rowcount={count}
      className="grid"
      data-first={first}
      style={style}
      onScroll={(e) => {
        if (e.currentTarget.clientHeight) {
          const top = Math.round(
            (e.currentTarget.scrollTop * last) / (range || 1),
          )
          setTop(top)
          if (live) {
            live.position.top = top
            live.position.left = e.currentTarget.scrollLeft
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
        stop()
      }}
      onPointerCancel={stop}
      onKeyDown={(e) => {
        const k = e.key.toLowerCase()
        if (e.ctrlKey && k === 'a') {
          e.preventDefault()
          if (count) setRects([[0, 0, count - 1, lastCol]])
        }
        if (e.ctrlKey && k === 'c') {
          e.preventDefault()
          copy()
        }
        if (k === 'escape') setRects([])
        const dest: Record<string, number> = {
          home: 0,
          end: last,
          pageup: first - visible,
          pagedown: first + visible,
          arrowdown: first + 1,
          arrowup: first - 1,
        }
        if (k in dest) {
          e.preventDefault()
          jump(dest[k])
        }
      }}
    >
      <div
        style={{
          width: GUTTER + w.reduce((a, b) => a + b, 0),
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
                <div key={name} role="columnheader">
                  <button
                    title={
                      prefs.操作提示 === '开启'
                        ? '单击排序，Shift 追加排序，Ctrl 选择整列'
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
                      const s: Sort = e.shiftKey ? [...sort] : []
                      if (idx < 0) s.push([j, false])
                      else if (!sort[idx][1])
                        s.splice(e.shiftKey ? idx : 0, 1, [j, true])
                      else if (e.shiftKey) s.splice(idx, 1)
                      onSort(s)
                    }}
                  >
                    {name}
                    {idx < 0
                      ? ''
                      : (sort[idx][1] ? ' ↓' : ' ↑') +
                        (sort.length > 1 ? idx + 1 : '')}
                  </button>
                  <i onPointerDown={(e) => resize(e, j)} title="拖动调整列宽" />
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
                  key={i}
                  i={i}
                  columns={columns}
                  rects={rects}
                  data={cache.get(Math.floor(i / PAGE))?.[i % PAGE]}
                />
              )
            },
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
