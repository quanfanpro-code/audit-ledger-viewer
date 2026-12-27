import { useState } from 'react'
import { Drawer } from './Drawer'
const month = (v: number) =>
  String(v).slice(0, 4) + '-' + String(v % 100).padStart(2, '0')
export type YearRanges = Record<
  number,
  {
    from: number
    to: number
    cumulative: [number, number][]
    adjustments: string[]
    missing: number[]
  }
>
export function PeriodPicker({
  start,
  end,
  from,
  to,
  periods,
  years,
  rawPeriod,
  adjustments,
  change,
}: {
  start: number
  end: number
  from: number
  to: number
  periods: string[]
  years: YearRanges
  rawPeriod?: string
  adjustments?: string[]
  change: (v: {
    from: number
    to: number
    rawPeriod: undefined
    adjustments: undefined
    start: string
    end: string
  }) => void
}) {
  const [open, show] = useState(false),
    [a, begin] = useState(0),
    [b, finish] = useState(0)
  const months = []
  for (
    let m = Math.floor(start / 100) * 100 + 1;
    m <= Math.floor(end / 100) * 100 + 12;
    m = m % 100 === 12 ? m + 89 : m + 1
  )
    months.push(
      <option key={m} value={m}>
        {month(m)}
      </option>,
    )
  function apply(from: number, to: number) {
    show(false)
    change({
      from,
      to,
      rawPeriod: undefined,
      adjustments: undefined,
      start: '',
      end: '',
    })
  }
  const list = [...new Set(periods.map((p) => +p.slice(0, 4)))]
    .filter((y) => years[y])
    .sort((x, y) => x - y)
  const unlocked = !rawPeriod && adjustments === undefined
  const shortcuts = list.map((y) => {
    const r = years[y]
    const title = [
      month(r.from) + ' 至 ' + month(r.to),
      ...r.cumulative.map(([a, b]) => (a % 100) + '–' + (b % 100) + '月累计'),
      ...r.adjustments,
      r.missing.length ? '缺' + r.missing.join('、') + '月' : '',
    ]
      .filter(Boolean)
      .join(' · ')
    return (
      <button
        key={y}
        title={title}
        aria-pressed={unlocked && from === r.from && to === r.to}
        onClick={() => apply(r.from, r.to)}
      >
        {y}年
      </button>
    )
  })
  const all = (
    <button aria-pressed={unlocked && !from && !to} onClick={() => apply(0, 0)}>
      全部
    </button>
  )
  const active = unlocked && from && years[Math.floor(from / 100)]
  const current =
    active && active.from === from && active.to === to ? active : undefined
  return (
    <>
      <span className="year-buttons">
        {shortcuts.slice(-5)}
        {all}
      </span>
      <button
        aria-label="选择期间"
        onClick={() => {
          begin(from || start)
          finish(to || end)
          show(true)
        }}
      >
        {from || to
          ? month(from || start) + ' 至 ' + month(to || end)
          : rawPeriod || '全部期间'}
        {!!current?.missing.length &&
          ' · 缺' + current.missing.join('、') + '月'}
        {!!current?.adjustments.length &&
          ' · ' + current.adjustments.join('、')}{' '}
        ▾
      </button>
      {open && (
        <Drawer title="选择期间" close={() => show(false)}>
          <div className="period-range">
            <select
              aria-label="起始月份"
              value={a}
              onChange={(e) => begin(+e.target.value)}
            >
              {months}
            </select>
            至
            <select
              aria-label="截止月份"
              value={b}
              onChange={(e) => finish(+e.target.value)}
            >
              {months}
            </select>
            <button
              disabled={a > b}
              className="primary"
              onClick={() => apply(a, b)}
            >
              确定
            </button>
            {a > b && <span role="alert">起始月份不能晚于截止月份</span>}
          </div>
          <div className="period-range">
            {shortcuts}
            {all}
          </div>
        </Drawer>
      )}
    </>
  )
}
