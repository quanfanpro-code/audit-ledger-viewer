import { useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { Drawer } from './Drawer'
export type Actions = {
  voucher?: () => void
  source?: () => void
  mark?: () => void
  save?: (tag: string, note: string) => void
  newTab?: () => void
  tag?: string
  note?: string
}
type Props = Actions & {
  x: number
  y: number
  close: () => void
  copy: (type: 'cell' | 'row' | 'headers') => void
}
export function ContextMenu({
  x,
  y,
  close,
  copy,
  voucher,
  source,
  mark,
  save,
  tag,
  note,
  newTab,
}: Props) {
  const [edit, setEdit] = useState(false)
  const menu = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const el = menu.current!
    el.style.top =
      Math.max(0, Math.min(y, innerHeight - el.offsetHeight - 4)) + 'px'
    el.style.left =
      Math.max(0, Math.min(x, innerWidth - el.offsetWidth - 4)) + 'px'
    el.querySelector('button:enabled')?.scrollIntoView({ block: 'nearest' })
    el.querySelector<HTMLButtonElement>('button:enabled')?.focus()
  }, [x, y])
  return createPortal(
    edit ? (
      <Drawer title="勾选与备注" close={close}>
        <form
          className="remark"
          onSubmit={(e) => {
            e.preventDefault()
            const form = new FormData(e.currentTarget)
            save?.(String(form.get('tag')), String(form.get('note')))
            close()
          }}
        >
          <label>
            标签
            <input aria-label="标签" name="tag" defaultValue={tag} />
          </label>
          <label>
            备注
            <textarea aria-label="备注" name="note" defaultValue={note} />
          </label>
          <button className="primary">保存并勾选</button>
        </form>
      </Drawer>
    ) : (
      <div
        className="dismiss"
        onContextMenu={(e) => {
          e.preventDefault()
          close()
        }}
        onClick={(e) => {
          if (e.target === e.currentTarget) close()
        }}
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            e.stopPropagation()
            close()
          }
        }}
      >
        <div className="popup" ref={menu} role="menu">
          {(
            [
              ['查看整张凭证', voucher],
              ['在新页签打开', newTab],
              ['查看原表来源', source],
              ['复制单元格', () => copy('cell')],
              ['复制整行', () => copy('row')],
              ['含表头复制', () => copy('headers')],
              ['勾选 / 取消勾选', mark],
            ] as const
          ).map(([label, fn]) => (
            <button
              key={label}
              disabled={!fn}
              onClick={() => {
                fn?.()
                close()
              }}
            >
              {label}
            </button>
          ))}
          <button disabled={!save} onClick={() => setEdit(true)}>
            勾选与备注
          </button>
        </div>
      </div>
    ),
    document.body,
  )
}
export type Source = {
  file: string
  sheet: string
  line: number
  labels: string[]
  row: string[]
  choice?: [string, string]
  metadata?: Record<string, string>
  traceLabels?: string[]
  trace?: string[][]
  members?: { line: number; row: string[] }[]
}
export function SourceDialog({
  source,
  close,
}: {
  source: Source
  close: () => void
}) {
  const [line, select] = useState(source.line)
  const current = source.members?.find((m) => m.line === line) ?? source
  return (
    <Drawer title="原表来源" close={close}>
      {source.members?.length ? (
        <div className="bar">
          由原表 {source.members.length} 行汇总
          {source.members.map((m) => (
            <button
              key={m.line}
              aria-pressed={m.line === current.line}
              onClick={() => select(m.line)}
            >
              第 {m.line} 行
            </button>
          ))}
        </div>
      ) : null}
      <h3>
        {source.file} / {source.sheet}　第 {current.line} 行
      </h3>
      {source.choice && <p>主辅助　{source.choice.join(' · ')}</p>}
      {source.metadata && (
        <details>
          <summary>账表说明</summary>
          {Object.entries(source.metadata).map(([k, v]) => (
            <p key={k}>
              {k}　{v}
            </p>
          ))}
        </details>
      )}
      {source.trace?.length ? (
        <details>
          <summary>本科目原始辅助余额（只读，分维度查看）</summary>
          {[...new Set(source.trace.map((r) => r[2]))].map((dim) => (
            <details key={dim}>
              <summary>{dim}</summary>
              {source
                .trace!.filter((r) => r[2] === dim)
                .map((r, i) => (
                  <p key={i}>
                    {r
                      .slice(3)
                      .map((v, j) => source.traceLabels?.[j + 3] + ' ' + v)
                      .join(' · ')}
                  </p>
                ))}
            </details>
          ))}
        </details>
      ) : null}
      {source.labels.map((s, i) => (
        <p key={i}>
          {s}　<span className="digits">{current.row?.[i]}</span>
        </p>
      ))}
    </Drawer>
  )
}
