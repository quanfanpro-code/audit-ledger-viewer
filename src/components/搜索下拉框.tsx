import {
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type FocusEvent,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
  type SelectHTMLAttributes,
} from 'react'
import { createPortal } from 'react-dom'
import './搜索下拉框.css'

type Props = Omit<SelectHTMLAttributes<HTMLSelectElement>, 'size' | 'multiple'> & {
  children?: ReactNode
  onSearch?: (query: string) => void
  footer?: ReactNode
  localFilter?: boolean
  remotePending?: boolean
  multi?: { values: string[]; onChange: (next: string[]) => void; clearValue: string }
}

type OptionItem = {
  index: number
  value: string
  label: string
  disabled: boolean
  hidden: boolean
  group: string
  groupKey: string
}

type Snapshot = {
  options: OptionItem[]
  selectedIndex: number
  selectedLabel: string
  value: string
  disabled: boolean
}

const EMPTY: Snapshot = {
  options: [],
  selectedIndex: -1,
  selectedLabel: '',
  value: '',
  disabled: false,
}

function optionText(text: string) {
  return text.replace(/\s+/g, ' ').trim()
}

function readSelect(select: HTMLSelectElement): Snapshot {
  const options: OptionItem[] = []
  let group = ''
  let groupKey = ''
  let lastGroup: Element | null = null
  let groupSeq = 0
  for (let i = 0; i < select.options.length; i += 1) {
    const opt = select.options[i]
    const parent = opt.parentElement
    if (parent && parent.tagName === 'OPTGROUP') {
      if (parent !== lastGroup) {
        lastGroup = parent
        groupSeq += 1
        group = optionText((parent as HTMLOptGroupElement).label || '')
        groupKey = group ? group + '#' + groupSeq : ''
      }
    } else {
      lastGroup = null
      group = ''
      groupKey = ''
    }
    const raw =
      opt.label || opt.textContent || opt.text || opt.value || ''
    options.push({
      index: i,
      value: opt.value,
      label: optionText(raw) || opt.value,
      disabled: !!opt.disabled || opt.matches(':disabled'),
      hidden: !!opt.hidden,
      group,
      groupKey,
    })
  }
  const selected =
    select.selectedIndex >= 0 && select.selectedIndex < options.length
      ? options[select.selectedIndex]
      : undefined
  return {
    options,
    selectedIndex: select.selectedIndex,
    selectedLabel: selected ? selected.label : '',
    value: select.value,
    disabled: select.matches(':disabled'),
  }
}

function signature(s: Snapshot) {
  return (
    s.selectedIndex +
    '\u0001' +
    s.value +
    '\u0001' +
    s.disabled +
    '\u0001' +
    s.options
      .map(
        (o) =>
          [o.index, o.value, o.label, o.disabled ? 1 : 0, o.hidden ? 1 : 0, o.groupKey].join(
            '\u0002',
          ),
      )
      .join('\u0003')
  )
}

export function 搜索下拉框({
  children,
  onChange,
  onClick,
  onMouseDown,
  onKeyDown,
  disabled,
  className,
  onSearch,
  footer,
  localFilter = true,
  remotePending,
  multi,
  ...rest
}: Props) {
  const uid = useId().replace(/:/g, '')
  const listId = uid + '-list'
  const selectRef = useRef<HTMLSelectElement>(null)
  const popupRef = useRef<HTMLDivElement>(null)
  const listRef = useRef<HTMLDivElement>(null)
  const searchRef = useRef<HTMLInputElement>(null)
  const composingRef = useRef(false)
  const signatureRef = useRef('')
  const openRef = useRef(false)
  const closingRef = useRef(false)
  const waitingSigRef = useRef('')

  const [snapshot, setSnapshot] = useState<Snapshot>(EMPTY)
  const [open, setOpen] = useState(false)
  const [portalTarget, setPortalTarget] = useState<HTMLElement | null>(null)
  const [query, setQuery] = useState('')
  const [composing, setComposing] = useState(false)
  const [active, setActive] = useState(-1)
  const [changeCount, changed] = useState(0)
  const queryRef = useRef('')
  const onSearchRef = useRef(onSearch)
  onSearchRef.current = onSearch

  const updateSearch = (next: string) => {
    queryRef.current = next
    setQuery(next)
    if (composingRef.current) return
    if (!localFilter) {
      waitingSigRef.current = next.trim() ? signatureRef.current : ''
    }
    onSearchRef.current?.(next)
  }

  const applySnapshot = (select: HTMLSelectElement) => {
    const next = readSelect(select)
    const sig = signature(next)
    if (sig !== signatureRef.current) {
      signatureRef.current = sig
      if (waitingSigRef.current && waitingSigRef.current !== sig) {
        waitingSigRef.current = ''
      }
      setSnapshot(next)
    }
  }

  useLayoutEffect(() => {
    const select = selectRef.current
    if (select) applySnapshot(select)
  }, [children, rest.value, rest.defaultValue, disabled, changeCount])

  const effectiveQuery = localFilter && !composing ? query : ''
  const remoteQuery = !localFilter && !composing ? query.trim() : ''
  const matches = useMemo(() => {
    if (!localFilter) {
      return snapshot.options.filter(
        (opt) =>
          !opt.hidden && !(remoteQuery !== '' && opt.value === ''),
      )
    }
    const tokens = effectiveQuery
      .trim()
      .toLowerCase()
      .split(/\s+/)
      .filter(Boolean)
    return snapshot.options.filter((opt) => {
      if (opt.hidden) return false
      if (!tokens.length) return true
      const hay = (opt.label + ' ' + opt.value).toLowerCase()
      return tokens.every((t) => hay.includes(t))
    })
  }, [snapshot.options, effectiveQuery, remoteQuery, localFilter])
  const internalWaiting =
    remoteQuery !== '' &&
    waitingSigRef.current !== '' &&
    waitingSigRef.current === signatureRef.current
  const remoteWaiting =
    remoteQuery !== '' &&
    (remotePending !== undefined ? remotePending : internalWaiting)
  const visibleMatches = useMemo(
    () => (remoteWaiting ? [] : matches),
    [remoteWaiting, matches],
  )
  const enabledMatches = useMemo(
    () => visibleMatches.filter((opt) => !opt.disabled),
    [visibleMatches],
  )

  const positionPopup = () => {
    const select = selectRef.current
    const pop = popupRef.current
    const list = listRef.current
    if (!select || !pop || !list) return
    const rect = select.getBoundingClientRect()
    const vw = window.innerWidth
    const vh = window.innerHeight
    const margin = 8
    const gap = 4
    const width = Math.min(vw - 16, Math.max(rect.width, 260))
    pop.style.width = Math.max(0, width) + 'px'
    pop.style.left =
      Math.max(margin, Math.min(rect.left, vw - width - margin)) + 'px'
    pop.style.top = '0px'
    list.style.maxHeight = 'none'
    let cap = 7
    let seen = 0
    for (const child of Array.from(list.children)) {
      if (child.classList.contains('ss-opt')) {
        if (seen >= 12) break
        seen += 1
      }
      cap += child.getBoundingClientRect().height
    }
    const chrome =
      pop.getBoundingClientRect().height - list.getBoundingClientRect().height
    const desired = chrome + cap
    const below = vh - rect.bottom - gap - margin
    const above = rect.top - gap - margin
    const openUp = below < desired && above > below
    const space = openUp ? above : below
    const listMax = Math.max(40, Math.min(cap, space - chrome))
    list.style.maxHeight = Math.max(0, listMax) + 'px'
    const popH = pop.getBoundingClientRect().height
    let top = openUp ? rect.top - gap - popH : rect.bottom + gap
    if (top < margin) top = margin
    if (top + popH > vh - margin) top = Math.max(margin, vh - margin - popH)
    pop.style.top = top + 'px'
    pop.dataset.up = openUp ? 'true' : 'false'
  }

  const closePopup = (restoreFocus = true) => {
    closingRef.current = true
    openRef.current = false
    const hadQuery = queryRef.current !== ''
    composingRef.current = false
    waitingSigRef.current = ''
    setComposing(false)
    setOpen(false)
    setQuery('')
    setActive(-1)
    queryRef.current = ''
    if (hadQuery) onSearchRef.current?.('')
    if (restoreFocus) selectRef.current?.focus({ preventScroll: true })
  }

  const openPopup = (initialQuery = '') => {
    const select = selectRef.current
    if (!select || select.matches(':disabled')) return
    applySnapshot(select)
    const target = (select.closest('dialog') as HTMLElement | null) || document.body
    closingRef.current = false
    openRef.current = true
    composingRef.current = false
    setComposing(false)
    setActive(-1)
    setPortalTarget(target)
    setOpen(true)
    if (initialQuery) updateSearch(initialQuery)
  }

  useLayoutEffect(() => {
    if (!open || !portalTarget) return
    const pop = popupRef.current
    if (!pop) return
    if (typeof pop.showPopover === 'function' && pop.matches(':not(:popover-open)')) {
      try {
        pop.showPopover()
      } catch {}
    }
    searchRef.current?.focus({ preventScroll: true })
  }, [open, portalTarget])

  useLayoutEffect(() => {
    if (!open) return
    const desired = remoteQuery
      ? remoteWaiting
        ? -1
        : enabledMatches[0]?.index ?? -1
      : !effectiveQuery.trim()
        ? matches.find((opt) => opt.index === snapshot.selectedIndex)?.index ??
          enabledMatches[0]?.index ??
          -1
        : enabledMatches[0]?.index ?? -1
    setActive((old) => (old === desired ? old : desired))
  }, [
    open,
    effectiveQuery,
    remoteQuery,
    remoteWaiting,
    matches,
    enabledMatches,
    snapshot.selectedIndex,
  ])

  useLayoutEffect(() => {
    if (open) positionPopup()
  }, [open, visibleMatches, footer, multi?.values])

  useLayoutEffect(() => {
    if (!open || active < 0) return
    const list = listRef.current
    const item = list?.querySelector<HTMLElement>('.ss-opt.active')
    if (list && item) {
      const top = item.offsetTop
      const bottom = top + item.offsetHeight
      if (top < list.scrollTop) list.scrollTop = top
      else if (bottom > list.scrollTop + list.clientHeight)
        list.scrollTop = bottom - list.clientHeight
    }
  }, [active, open, effectiveQuery, snapshot])

  useLayoutEffect(() => {
    if (!open) return
    const onPointerDown = (e: PointerEvent) => {
      const select = selectRef.current
      const pop = popupRef.current
      const target = e.target as Node | null
      if (!target) return
      if (select?.contains(target) || pop?.contains(target)) return
      closePopup(false)
    }
    const onScroll = (e: Event) => {
      if (popupRef.current?.contains(e.target as Node)) return
      positionPopup()
    }
    document.addEventListener('pointerdown', onPointerDown, true)
    window.addEventListener('resize', positionPopup)
    window.addEventListener('scroll', onScroll, true)
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true)
      window.removeEventListener('resize', positionPopup)
      window.removeEventListener('scroll', onScroll, true)
    }
  }, [open])

  const choose = (opt: OptionItem) => {
    if (opt.disabled || opt.hidden || remoteWaiting) return
    const select = selectRef.current
    if (!select || select.matches(':disabled')) return
    if (multi) {
      const values = multi.values
      multi.onChange(opt.value === multi.clearValue ? [] : values.includes(opt.value)
        ? values.filter(v => v !== opt.value)
        : [...values, opt.value])
      searchRef.current?.focus({ preventScroll: true })
      return
    }
    const setter = Object.getOwnPropertyDescriptor(
      HTMLSelectElement.prototype,
      'value',
    )?.set
    if (setter) setter.call(select, opt.value)
    else select.value = opt.value
    select.dispatchEvent(new Event('input', { bubbles: true }))
    select.dispatchEvent(new Event('change', { bubbles: true }))
    closePopup(true)
  }

  const handleChange = (e: ChangeEvent<HTMLSelectElement>) => {
    onChange?.(e)
    changed((v) => v + 1)
  }

  const handleClick = (e: MouseEvent<HTMLSelectElement>) => {
    onClick?.(e)
    if (e.defaultPrevented || e.button !== 0 || openRef.current) return
    // 鼠标已在按下时处理，只补键盘和标签转发的点击。
    if (e.detail && document.elementFromPoint(e.clientX, e.clientY) === e.currentTarget) return
    e.preventDefault()
    openPopup()
  }

  const handleMouseDown = (e: MouseEvent<HTMLSelectElement>) => {
    onMouseDown?.(e)
    if (e.defaultPrevented) return
    if (e.button !== 0) return
    const select = selectRef.current
    if (!select || select.matches(':disabled')) return
    e.preventDefault()
    if (openRef.current) closePopup(true)
    else openPopup()
  }

  const handleKeyDown = (e: KeyboardEvent<HTMLSelectElement>) => {
    onKeyDown?.(e)
    if (e.defaultPrevented) return
    const native = e.nativeEvent
    if (native.isComposing || composingRef.current || native.keyCode === 229)
      return
    if (e.ctrlKey || e.metaKey) return
    if (e.key === 'Escape' && open) {
      e.preventDefault()
      closePopup(true)
      return
    }
    if (
      e.key === 'ArrowDown' ||
      e.key === 'ArrowUp' ||
      e.key === 'Enter' ||
      e.key === ' ' ||
      e.key === 'F4'
    ) {
      e.preventDefault()
      openPopup()
      return
    }
    if (!e.altKey && e.key.length === 1) {
      e.preventDefault()
      openPopup(e.key.toLowerCase())
    }
  }

  const handlePopupKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const native = e.nativeEvent
    if (native.isComposing || composingRef.current || native.keyCode === 229)
      return
    if (e.key === 'Escape') {
      e.preventDefault()
      e.stopPropagation()
      closePopup(true)
      return
    }
    if (e.key === 'Tab') {
      const pop = popupRef.current
      if (!pop) return
      const focusables = Array.from(
        pop.querySelectorAll<HTMLElement>('input, button, [href], [tabindex]'),
      ).filter(
        (el) =>
          !el.hasAttribute('disabled') &&
          el.tabIndex >= 0 &&
          el.offsetParent !== null,
      )
      const index = focusables.indexOf(document.activeElement as HTMLElement)
      if (e.shiftKey) {
        if (index <= 0) {
          closePopup(true)
          return
        }
        e.preventDefault()
        focusables[index - 1]?.focus()
        return
      }
      if (index < 0 || index === focusables.length - 1) {
        closePopup(true)
        return
      }
      e.preventDefault()
      focusables[index + 1]?.focus()
      return
    }
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      if (!(e.target instanceof HTMLInputElement)) return
      e.preventDefault()
      if (!enabledMatches.length) return
      const current = enabledMatches.findIndex((opt) => opt.index === active)
      let next: number
      if (current < 0)
        next = e.key === 'ArrowDown' ? 0 : enabledMatches.length - 1
      else
        next =
          (current + (e.key === 'ArrowDown' ? 1 : -1) + enabledMatches.length) %
          enabledMatches.length
      setActive(enabledMatches[next].index)
      return
    }
    if (e.key === 'Enter' && e.target instanceof HTMLInputElement) {
      e.preventDefault()
      if (remoteWaiting) return
      const opt = visibleMatches.find((x) => x.index === active)
      if (opt && !opt.disabled) choose(opt)
    }
  }

  const handlePopupBlur = (e: FocusEvent<HTMLDivElement>) => {
    if (closingRef.current || !openRef.current) return
    const next = e.relatedTarget as Node | null
    if (next && popupRef.current?.contains(next)) return
    closePopup(false)
  }

  const faceLabel = multi?.values.length ? '已选 ' + multi.values.length + ' 项' : snapshot.selectedLabel
  const isDisabled = !!disabled || snapshot.disabled

  return (
    <span
      className="ss"
      data-label={rest['aria-label']}
      data-open={open ? 'true' : undefined}
      data-disabled={isDisabled ? 'true' : undefined}
    >
      <select
        {...rest}
        ref={selectRef}
        className={className}
        disabled={disabled}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        onChange={handleChange}
        onClick={handleClick}
        onMouseDown={handleMouseDown}
        onKeyDown={handleKeyDown}
      >
        {children}
      </select>
      <span className="ss-face" aria-hidden="true">
        <span className="ss-value">{faceLabel}</span>
        <span className="ss-arrow" />
      </span>
      {open &&
        portalTarget &&
        createPortal(
          <div
            ref={popupRef}
            className="ss-pop"
            popover="manual"
            data-label={rest['aria-label']}
            onKeyDown={handlePopupKeyDown}
            onBlur={handlePopupBlur}
          >
            <div className="ss-search">
              <svg
                width="14"
                height="14"
                viewBox="0 0 16 16"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.4"
                aria-hidden="true"
              >
                <circle cx="6.5" cy="6.5" r="4.6" />
                <path d="M10 10l4 4" />
              </svg>
              <input
                ref={searchRef}
                role="combobox"
                aria-label="搜索选项"
                aria-autocomplete="list"
                aria-controls={listId}
                aria-expanded="true"
                aria-activedescendant={
                  active >= 0 ? uid + '-opt-' + active : undefined
                }
                autoComplete="off"
                placeholder="搜索编码或名称"
                value={query}
                onCompositionStart={() => {
                  composingRef.current = true
                  setComposing(true)
                }}
                onCompositionEnd={(e) => {
                  composingRef.current = false
                  setComposing(false)
                  updateSearch(e.currentTarget.value)
                }}
                onChange={(e) => updateSearch(e.currentTarget.value)}
              />
              {query && (
                <button
                  type="button"
                  className="ss-clear"
                  aria-label="清空搜索"
                  tabIndex={-1}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => {
                    updateSearch('')
                    searchRef.current?.focus({ preventScroll: true })
                  }}
                >
                  ×
                </button>
              )}
            </div>
            <div
              ref={listRef}
              id={listId}
              className="ss-list"
              role="listbox"
              aria-multiselectable={multi ? true : undefined}
              aria-label="下拉选项"
              onMouseDown={(e) => {
                if (e.target instanceof HTMLElement && e.target.closest('.ss-opt'))
                  e.preventDefault()
              }}
            >
              {visibleMatches.length === 0 ? (
                <div className="ss-none" role="status">
                  {remoteWaiting ? '正在搜索…' : '没有匹配项，试试其他关键词'}
                </div>
              ) : (
                visibleMatches.map((opt, i) => {
                  const prev = i > 0 ? visibleMatches[i - 1] : undefined
                  return (
                    <FragmentItem
                      key={opt.index + ':' + opt.value}
                      opt={opt}
                      showGroup={!!opt.groupKey && opt.groupKey !== prev?.groupKey}
                      selected={multi
                        ? opt.value === multi.clearValue ? !multi.values.length : multi.values.includes(opt.value)
                        : opt.index === snapshot.selectedIndex}
                      active={opt.index === active}
                      id={uid + '-opt-' + opt.index}
                      onChoose={() => choose(opt)}
                      onHover={() => {
                        if (!opt.disabled) setActive(opt.index)
                      }}
                    />
                  )
                })
              )}
            </div>
            {footer && <div className="ss-foot">{footer}</div>}
          </div>,
          portalTarget,
        )}
    </span>
  )
}

// 清空项由调用者指定，空编码仍可作为独立候选。
export function 多选下拉框({ values, onChange, clearValue, ...props }: Pick<Props, 'aria-label' | 'children'> & NonNullable<Props['multi']>) {
  return <搜索下拉框 {...props} value={clearValue} multi={{ values, onChange, clearValue }} />
}

function FragmentItem({
  opt,
  showGroup,
  selected,
  active,
  id,
  onChoose,
  onHover,
}: {
  opt: OptionItem
  showGroup: boolean
  selected: boolean
  active: boolean
  id: string
  onChoose: () => void
  onHover: () => void
}) {
  return (
    <>
      {showGroup && (
        <div className="ss-group" role="presentation">
          {opt.group}
        </div>
      )}
      <div
        id={id}
        className={'ss-opt' + (active ? ' active' : '')}
        role="option"
        aria-selected={selected}
        aria-disabled={opt.disabled}
        onClick={() => {
          if (!opt.disabled) onChoose()
        }}
        onMouseEnter={onHover}
      >
        <span>{opt.label}</span>
      </div>
    </>
  )
}
