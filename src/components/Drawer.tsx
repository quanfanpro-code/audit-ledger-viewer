import { useLayoutEffect, useRef, type ReactNode } from 'react'
export function Drawer({
  title,
  close,
  children,
}: {
  title: string
  close: () => void
  children: ReactNode
}) {
  const dialog = useRef<HTMLDialogElement>(null)
  useLayoutEffect(() => {
    const node = dialog.current!
    node.showModal()
    return () => node.close()
  }, [])
  return (
    <dialog
      ref={dialog}
      className="drawer"
      aria-label={title}
      onCancel={close}
      onClick={(e) => {
        if (
          e.target === e.currentTarget &&
          e.clientX < e.currentTarget.getBoundingClientRect().left
        )
          close()
      }}
    >
      <div className="drawer-title">
        <strong>{title}</strong>
        <button aria-label="关闭抽屉" onClick={close}>
          ×
        </button>
      </div>
      {children}
    </dialog>
  )
}
