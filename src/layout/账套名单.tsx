import { useEffect, useRef, useState } from 'react'
import { call } from '../Import'

type Item = { file: string; status: string }
export function BookList({
  folder,
  open,
  close,
}: {
  folder: string
  open: (file: string, separate: boolean) => void
  close: () => void
}) {
  const [rows, set] = useState<Item[]>([])
  const [query, search] = useState('')
  const [error, warn] = useState('')
  const [menu, show] = useState<{ file: string; x: number; y: number }>()
  const list = useRef<HTMLDivElement>(null)
  const positioned = useRef(false)
  const filtered = rows.filter((r) =>
    r.file.slice(0, -10).toLowerCase().includes(query.trim().toLowerCase()),
  )
  useEffect(() => {
    if (!folder) return
    let live = true,
      pending = false
    const refresh = async () => {
      if (pending) return
      pending = true
      try {
        const updated = await call<Item[]>('folderList')
        if (live) {
          warn('')
          set(updated)
          show((old) =>
            old && updated.some((r) => r.file === old.file && !r.status)
              ? old
              : undefined,
          )
        }
      } catch (e) {
        if (live) {
          warn(String(e))
          set([])
          show(undefined)
        }
      } finally {
        pending = false
      }
    }
    void refresh()
    const timer = setInterval(refresh, 1500)
    window.addEventListener('focus', refresh)
    return () => {
      live = false
      clearInterval(timer)
      window.removeEventListener('focus', refresh)
    }
  }, [folder])
  useEffect(() => {
    if (!positioned.current && rows.length) {
      list.current
        ?.querySelector('.current-book')
        ?.scrollIntoView({ block: 'nearest' })
      positioned.current = true
    }
  }, [rows])
  useEffect(() => {
    const escape = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !e.isComposing) {
        e.preventDefault()
        if (menu) show(undefined)
        else close()
      }
    }
    window.addEventListener('keydown', escape)
    return () => window.removeEventListener('keydown', escape)
  }, [menu, close])
  return (
    <div
      className="dismiss"
      onClick={close}
      onContextMenu={(e) => e.preventDefault()}
    >
      <div
        className="popup folder-popup"
        onClick={(e) => {
          e.stopPropagation()
          show(undefined)
        }}
      >
        <input
          autoFocus
          value={query}
          title={folder}
          placeholder="搜索公司编码或名称"
          aria-label="搜索公司编码或名称"
          onChange={(e) => search(e.target.value)}
        />
        <div ref={list} className="book-list" onScroll={() => show(undefined)}>
          {!filtered.length && (
            <p>
              {error ||
                (!folder
                  ? '请从首页或账套操作打开文件夹'
                  : query
                    ? '没有匹配的账套'
                    : '文件夹内没有账套')}
            </p>
          )}
          {filtered.map(({ file, status }) => {
            const here = status === '当前窗口'
            return (
              <button
                key={file}
                className={here ? 'current-book' : ''}
                title={file}
                disabled={!!status && !here}
                onClick={() => {
                  if (menu) return
                  if (here) close()
                  else open(file, false)
                }}
                onContextMenu={(e) => {
                  e.preventDefault()
                  show(
                    status
                      ? undefined
                      : {
                          file,
                          x: Math.min(innerWidth - 190, e.clientX),
                          y: Math.min(innerHeight - 56, e.clientY),
                        },
                  )
                }}
              >
                <span>{file.slice(0, -10)}</span>
                {status && <small>{status}</small>}
              </button>
            )
          })}
        </div>
        {menu && (
          <div className="popup" style={{ left: menu.x, top: menu.y }}>
            <button autoFocus onClick={() => open(menu.file, true)}>
              在新窗口打开
            </button>
          </div>
        )}
      </div>
    </div>
  )
}
