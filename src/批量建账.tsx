import { useState, useRef } from 'react'
import { call } from './Import'
type Result = {
  ok?: boolean
  skipped?: boolean
  unassigned?: boolean
  error?: string
  note?: string
  files?: number
  years?: number[]
  count?: number
}
type Plan = { names: string[]; output: string }
export function BatchBooks({
  source,
  parent,
  open,
  close,
}: {
  source: string
  parent: string
  open: (index: number) => Promise<void>
  close: () => void
}) {
  const [folder, setFolder] = useState(parent)
  const [plan, setPlan] = useState<Plan>()
  const [rows, setRows] = useState<Result[]>([])
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [running, setRunning] = useState(false)
  const [stopping, setStopping] = useState(false)
  const stop = useRef(false)
  const [elapsed, setElapsed] = useState('')
  const done = rows.length
  const count = rows.filter((r) => r.ok && !r.note).length
  const failed = rows.filter((r) => r.error).length
  const skipped = rows.filter((r) => r.skipped).length
  const unassigned = rows.filter((r) => r.unassigned).length
  const partial = rows.filter((r) => r.ok && r.note).length
  async function run(task: () => Promise<void>) {
    if (busy) return
    setBusy(true)
    setError('')
    try {
      await task()
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(false)
    }
  }
  async function start() {
    const t = performance.now()
    setRunning(true)
    try {
      const next = await call<Plan>('bulkBegin')
      setPlan(next)
      for (let index = 0; index < next.names.length && !stop.current; index++) {
        const row = await call<Result>('bulkNext', { index })
        setRows((old) => [...old, row])
      }
    } finally {
      setRunning(false)
      setElapsed(((performance.now() - t) / 1000).toFixed(1))
    }
  }
  return (
    <dialog
      className="pop new-book bulk-books"
      aria-labelledby="bulk-title"
      ref={(el) => {
        if (el && !el.open) el.showModal()
      }}
      onCancel={(e) => (busy ? e.preventDefault() : close())}
    >
      <header>
        <strong id="bulk-title">批量生成账套</strong>
        {running ? (
          <button
            disabled={stopping}
            onClick={() => {
              stop.current = true
              setStopping(true)
            }}
          >
            {stopping ? '正在完成当前主体' : '当前主体完成后停止'}
          </button>
        ) : (
          <button disabled={busy} onClick={close}>
            {plan ? '关闭' : '取消'}
          </button>
        )}
      </header>
      {error && <p role="alert">{error}</p>}
      {!plan ? (
        <form
          onSubmit={(e) => {
            e.preventDefault()
            void run(start)
          }}
        >
          <p>
            可按主体分文件夹，也可将账表平铺在总目录或混放。只读取总目录和下一级文件夹。无法归户的散表单独列出。每次生成新目录，保留原表与旧账。
          </p>
          <label htmlFor="bulk-source">账表总目录</label>
          <input id="bulk-source" readOnly value={source} title={source} />
          <label htmlFor="bulk-parent">保存位置</label>
          <div>
            <input id="bulk-parent" readOnly value={folder} title={folder} />
            <button
              type="button"
              disabled={busy}
              onClick={() =>
                run(async () => setFolder(await call<string>('bulkParent')))
              }
            >
              更换位置
            </button>
          </div>
          <div>
            <button className="primary" disabled={busy}>
              {busy ? '正在扫描…' : '开始生成'}
            </button>
          </div>
        </form>
      ) : (
        <>
          <p title={plan.output}>{plan.output}</p>
          <progress
            aria-label="处理进度"
            value={done}
            max={plan.names.length}
          />
          <section role="status">
            <b>
              {running
                ? '正在处理'
                : done === plan.names.length
                  ? '处理完成'
                  : '已停止'}
              {'　'}
              {done} / {plan.names.length}
            </b>
            <span>
              已生成 {count}　未生成 {failed}　跳过 {skipped}
              {unassigned ? '　未归户 ' + unassigned : ''}
              {partial ? '　部分导入 ' + partial : ''}
              {!running ? '　用时 ' + elapsed + ' 秒' : ''}
            </span>
            {running && <p>{plan.names[done]}</p>}
          </section>
          <div className="bulk-list">
            {rows.map((row, index) => (
              <div key={index}>
                <div>
                  <b>{plan.names[index]}</b>
                  {row.ok && (
                    <small>
                      {row.years?.length ? row.years.join('、') + ' 年　' : ''}
                      {row.files} 份文件
                      {row.count
                        ? '　' + row.count.toLocaleString() + ' 条分录'
                        : ''}
                    </small>
                  )}
                  {(row.note || row.error) && (
                    <small>
                      {row.ok ? '部分导入　' : ''}
                      {row.error || row.note}
                    </small>
                  )}
                </div>
                {row.ok ? (
                  <button
                    disabled={busy}
                    onClick={() =>
                      run(async () => {
                        await open(index)
                        close()
                      })
                    }
                  >
                    打开账套
                  </button>
                ) : (
                  <span>
                    {row.skipped
                      ? '跳过'
                      : row.unassigned
                        ? '未归户'
                        : '未生成'}
                  </span>
                )}
              </div>
            ))}
          </div>
          {!running && (
            <div className="bulk-actions">
              <button
                className="primary"
                disabled={busy}
                onClick={() => run(() => call<void>('bulkFolder'))}
              >
                打开结果目录
              </button>
            </div>
          )}
        </>
      )}
    </dialog>
  )
}
