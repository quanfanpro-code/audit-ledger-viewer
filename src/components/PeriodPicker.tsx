import { useState } from 'react'
import { Drawer } from './Drawer'
const month = (v: number) =>
  String(v).slice(0, 4) + '-' + String(v % 100).padStart(2, '0')
export function PeriodPicker({
  start,
  end,
  from,
  to,
  change,
}: {
  start: number
  end: number
  from: number
  to: number
  change: (v: { from: number; to: number }) => void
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
    change({ from, to })
  }
  const year = Math.floor(a / 100) * 100
  return (
    <>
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
          : '全部期间'}{' '}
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
            <button
              title="账套最新年度年初至末期"
              onClick={() => apply(Math.floor(end / 100) * 100 + 1, end)}
            >
              本年
            </button>
            <button
              title="起始月份所在年度，含调整期"
              onClick={() => apply(year + 1, year + 12)}
            >
              全年
            </button>
            <button onClick={() => apply(0, 0)}>全部期间</button>
          </div>
        </Drawer>
      )}
    </>
  )
}
