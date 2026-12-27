import { useEffect, useState, type ReactNode } from 'react'
export type Tab = { id: string; title: string; pinned: boolean }
export type Action = '切换' | '固定' | '复制' | '关闭' | '关闭其他' | '恢复'
export function TabBar({
  name,
  items,
  active,
  act,
  children,
  compare,
  focus,
  split,
  toggle,
  theme,
  restore,
}: {
  name: string
  items: Tab[]
  active: string
  act: (id: string, action: Action) => void
  children: ReactNode
  compare: boolean
  focus: boolean
  split: () => void
  toggle: () => void
  theme: ReactNode
  restore: boolean
}) {
  const [menu, show] = useState<{ tab?: Tab; x: number }>()
  useEffect(() => {
    document
      .querySelector('.book-tabs .chosen')
      ?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }, [active])
  useEffect(() => {
    if (!menu) return
    const esc = (e: KeyboardEvent) => {
      if (e.key === 'Escape') show(undefined)
    }
    window.addEventListener('keydown', esc)
    return () => window.removeEventListener('keydown', esc)
  }, [menu])
  const tab = menu?.tab
  return (
    <header className="topbar">
      <button
        className="book"
        aria-label="账套菜单"
        title={name}
        onClick={() => show({ x: 4 })}
      >
        <span>{name}</span> ▾
      </button>
      <div
        className="book-tabs"
        role="tablist"
        onWheel={(e) => {
          e.currentTarget.scrollLeft += e.deltaY
        }}
      >
        {items.map((t) => (
          <div
            key={t.id}
            className={active === t.id ? 'chosen' : ''}
            onContextMenu={(e) => {
              e.preventDefault()
              show({ tab: t, x: Math.min(e.clientX, innerWidth - 194) })
            }}
          >
            <button
              role="tab"
              title={t.title}
              aria-selected={active === t.id}
              onClick={() => act(t.id, '切换')}
            >
              {t.pinned ? '◆ ' : ''}
              {t.title}
            </button>
            {!t.pinned && (
              <button
                aria-label={'关闭' + t.title}
                onClick={() => act(t.id, '关闭')}
              >
                ×
              </button>
            )}
          </div>
        ))}
      </div>
      <div className="spacer" />
      <button
        disabled={items.length < 2}
        aria-pressed={compare}
        onClick={split}
      >
        并排对照
      </button>
      <button onClick={toggle} title="F11">
        {focus ? '退出聚焦' : '聚焦看账'}
      </button>
      {theme}
      {menu && (
        <div className="dismiss" onClick={() => show(undefined)}>
          <div className="popup" role="menu" style={{ left: menu.x, top: 34 }}>
            {tab ? (
              <>
                <button onClick={() => act(tab.id, '固定')}>
                  {tab.pinned ? '取消固定' : '固定页签'}
                </button>
                <button onClick={() => act(tab.id, '复制')}>复制页签</button>
                <button onClick={() => act(tab.id, '关闭其他')}>
                  关闭其他
                </button>
              </>
            ) : (
              children
            )}
            <button disabled={!restore} onClick={() => act(active, '恢复')}>
              恢复刚关闭页签
            </button>
          </div>
        </div>
      )}
    </header>
  )
}
