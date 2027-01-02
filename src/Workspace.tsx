import { 搜索下拉框 } from './components/搜索下拉框'
import {
  AccountContext,
  accountDisplay,
  buildAccountHierarchy,
  useAccounts,
} from './format'
import { Dimensions } from './views/映射规则中心'
import {
  VoucherTools,
  VoucherPaper,
  directory,
  type Directory,
  type Origin,
  type Nav,
  voucherNav,
} from './views/凭证查阅'
import {
  JournalTools,
  AccountTree,
  journalFields,
  journalNames,
  journalWidths,
  monthlyRows,
  type Account,
} from './views/序时账与明细'
import { AuxTools, crossSummary, auxWidths, auxLink } from './views/辅助账'

import { Display, type useSettings, amountText } from './偏好'
import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { Channel, invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { PeriodPicker, type YearRanges } from './components/PeriodPicker'
import { Drawer } from './components/Drawer'
import {
  SourceDialog,
  type Source,
  type Actions,
} from './components/ContextMenu'
import { Grid, type Position, type RecordRow, type Total } from './Grid'
import { withHeaders, writeTable, type Rect, type Sort } from './ledger'
import {
  call,
  ImportPanel,
  review,
  Templates,
  type Card,
  type History,
  type Trial,
} from './Import'
import './workspace.css'
import { BatchBooks } from './批量建账'
import { OriginalSheet } from './views/原表查阅'
import { exportSheet } from './components/报表归属'
import { Finance } from './Finance'
import { Stage } from './Stage'
import { Sidebar, pages } from './layout/Sidebar'
import { BookList } from './layout/账套名单'
import { TabBar, type Action, type Tab } from './layout/TabBar'
import { types } from './Finance'
import { useDisplay } from './偏好'
type Book = {
  profitTitle?: string
  revision: number
  org: string
  book: string
  path: string
  start: number
  end: number
  periods: string[][]
  years: YearRanges
  estimate: boolean
  journalOnly: boolean
  hasSources: boolean
}
const estimateLabel = '无余额表时按期初为0推算'
const estimateHelp =
  '默认关闭。仅在客户未提供余额表、可从建账时点按零起算时开启。逐年累计序时账，已有真实余额表的科目始终优先用原表。'
import {
  project,
  displayDims,
  BalanceTools,
  balanceRows,
  balanceFields,
  balanceNames,
  balanceWidths,
  balanceTotals,
  categoryIndex,
  accountCell,
  type Totals,
  units4,
  decimal4,
} from './views/科目余额表'
export type Info = {
  balanceRange?: { label: string; key: string; from?: number | null; to?: number | null; rawPeriod?: string }
  balanceRanges?: { label: string; key: string }[]
  sourceQuery?: object
  nav?: Nav
  tag?: string
  directory?: Directory
  remark?: string
  cross?: Record<string, string>
  rows?: RecordRow[]
  children?: Awaited<ReturnType<typeof balanceRows>>['children']
  fullTotals?: Totals
  filteredTotals?: Totals
  colKeys?: string[]
  epoch: number
  cols: string[]
  lines: boolean
  debit: number
  credit: number
  open: number | null
  note: string
  count: number
}
export type Filter = {
  balanceMode?: '原表' | '推算' | '辅助汇总'
  balanceRangeKey?: string
  runningBalance?: boolean
  auxSource?: string
  rawPeriod?: string
  adjustments?: string[]
  amountMode?: string
  amountTol?: string
  redOnly?: boolean
  monthly?: boolean
  unassigned?: string
  splitAccount?: boolean
  optional?: string[]
  dimFilters?: [string, string][]
  crossDim?: string
  tree?: boolean
  hideAllZero: boolean
  levelMode: 'upto' | 'exact' | 'leaf'
  custom?: boolean
  quantity?: boolean
  net?: boolean
  auxOpen: Record<string, string>
  auxKeys?: string[]
  auxPeriodKeys?: [number, string][]
  businessOnly?: boolean
  exactAux?: boolean
  leading?: number
  codes?: string[]
  exactCode?: boolean
  page: string
  from: number
  to: number
  sort: Sort
  sortKeys?: [string, boolean][]
  code: string
  search: string
  number: string
  aux: string
  include: string
  exclude: string
  side: string
  start: string
  end: string
  low: string
  high: string
  level: number
  expand: string[]
  zero: boolean
  idle: boolean
  full: boolean
  voucher: string
}
type View = {
  origin?: Origin
  nav?: Nav
  subject?: string
  q: Filter
  rects: Rect[]
  position: Position
}
const blank: Filter = {
  page: '余额',
  from: 0,
  to: 0,
  sort: [],
  code: '',
  search: '',
  number: '',
  aux: '',
  include: '',
  exclude: '',
  side: '',
  start: '',
  end: '',
  low: '',
  high: '',
  level: 1,
  levelMode: 'upto',
  hideAllZero: true,
  auxOpen: {},
  expand: [],
  zero: false,
  idle: false,
  full: false,
  voucher: '',
}
const fresh = (q: Filter): View => ({
  q,
  rects: [],
  position: { top: 0, left: 0 },
})
const help = {
  导入前强制预览:
    '第一次导账会自动弹出识别确认卡，不必点这里。同格式的表再导入时，软件会记住列规则，没有需要选择的覆盖范围等事项时就直接导入。想每次都先看一眼确认卡，就从这里选文件。',
  导入结构映射:
    '第一次导账用不到。导完才发现把本年累计当成了本月发生，或借贷列选反了？在这里改好列规则，重导账套里保存的原表，不用删账套。',
  单位与辅助维度:
    '在这里改公司或账簿名称。一个科目同时挂客户、项目等多个标签时，也能改按哪个标签归集往来。软件通常会自动判断，第一次导账在确认卡上就能改。',
}

function HelpButton({
  label,
  onClick,
}: {
  label: keyof typeof help
  onClick: () => void
}) {
  const [visible, show] = useState(false)
  const button = useRef<HTMLButtonElement>(null)
  const tip = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    if (!visible) return
    const place = () => {
      const box = button.current!.getBoundingClientRect()
      const card = tip.current!
      card.style.left =
        Math.max(
          8,
          Math.min(box.right + 16, innerWidth - card.offsetWidth - 8),
        ) + 'px'
      card.style.top =
        Math.max(8, Math.min(box.top, innerHeight - card.offsetHeight - 8)) +
        'px'
    }
    place()
    window.addEventListener('resize', place)
    window.addEventListener('scroll', place, true)
    return () => {
      window.removeEventListener('resize', place)
      window.removeEventListener('scroll', place, true)
    }
  }, [visible])
  return (
    <>
      <button
        ref={button}
        aria-describedby={visible ? label : undefined}
        onMouseEnter={() => show(true)}
        onMouseLeave={() => show(false)}
        onFocus={() => show(true)}
        onBlur={() => show(false)}
        onKeyDown={(e) => {
          if (e.key === 'Escape') show(false)
        }}
        onClick={() => {
          show(false)
          onClick()
        }}
      >
        {label}
      </button>
      {visible && (
        <div className="nav-help" role="tooltip" id={label} ref={tip}>
          {help[label]}
        </div>
      )}
    </>
  )
}

function NewBook({
  create,
  cancel,
}: {
  create: (dir: string, name: string) => Promise<void>
  cancel: () => void
}) {
  const [dir, setDir] = useState('')
  const [name, setName] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const stem = name.trim().replace(/\.auditbook$/i, '')
  const preview =
    dir && stem && dir.replace(/\\$/, '') + '\\' + stem + '.auditbook'

  async function submit() {
    if (!dir) return setError('请选择账套存储目录')
    if (!stem) return setError('请输入账套名称')
    if (/[ .]$/.test(stem)) return setError('账套名称不能以空格或句点结尾')
    if (/[\\/:*?"<>|\p{Cc}]/u.test(stem))
      return setError('账套名称不能包含 \\ / : * ? " < > | 或控制字符')
    await create(dir, name)
  }
  async function pickDir() {
    const folder = await call<string | null>('pickDir')
    if (folder) setDir(folder)
  }
  async function run(action: () => Promise<void>) {
    setBusy(true)
    setError('')
    try {
      await action()
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(false)
    }
  }
  return (
    <dialog
      ref={(el) => el?.showModal()}
      className="pop new-book"
      aria-labelledby="new-title"
      onCancel={(e) => (busy ? e.preventDefault() : cancel())}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault()
          void run(submit)
        }}
      >
        <strong id="new-title">新建账套</strong>
        <p>
          这一步只用来选定空白账套文件（.auditbook）存在哪里、叫什么名字；建好后再导入客户的科目余额表和序时账。
        </p>
        {error && (
          <span role="alert" className="warn">
            {error}
          </span>
        )}
        <label htmlFor="book-dir">
          1. 账套存储目录{error && !dir && ' · 这里需要选择'}
        </label>
        <div>
          <input
            aria-invalid={!!error && !dir}
            id="book-dir"
            readOnly
            value={dir}
            title={dir}
            placeholder="请选择文件夹"
          />
          <button type="button" disabled={busy} onClick={() => run(pickDir)}>
            选择文件夹
          </button>
        </div>
        <label htmlFor="book-name">
          2. 账套名称{error && dir && ' · 这里需要填写'}
        </label>
        <input
          id="book-name"
          aria-invalid={!!error && !!dir}
          value={name}
          disabled={busy}
          placeholder="例如：明川商贸2025年账套"
          onChange={(e) => {
            setName(e.target.value)
            setError('')
          }}
        />
        <small>
          {preview ? '将保存到 ' + preview : '自动补上 .auditbook 后缀'}
        </small>
        <div>
          <button type="button" disabled={busy} onClick={cancel}>
            取消
          </button>
          <button className="primary" disabled={busy}>
            确定新建
          </button>
        </div>
      </form>
    </dialog>
  )
}

type Sheet = Tab & {
  view: View
  stack: View[]
  initial: string
  stage: string
  zoom: number
  origin?: string
  range?: [number, number]
}
function makeTab(name: string, view?: View): Sheet {
  const stage = types.includes(name)
    ? '财务分析'
    : [
          '资产负债表',
          '利润表',
          '业务活动表',
          '收益及收益分配表',
          '科目映射',
        ].includes(name)
      ? '财务报表'
      : [
            '对方科目分析',
            '班福分析',
            '分配明细',
            '损益结转核对',
            '体检',
            '凭证清单',
            '分录清单',
            '重分类规则',
            '跨年科目对照',
            '月间分析',
            '往来重分类',
            '账龄分析',
            '余额来源',
            '账龄核实记录',
          ].includes(name)
        ? name
        : ''
  return {
    id: crypto.randomUUID(),
    title: pages[name] ?? name,
    pinned: false,
    initial: name,
    stage,
    view: view ?? fresh({ ...blank, page: name }),
    stack: [],
    zoom: 1,
  }
}
function caption(
  { q, subject }: View,
  account: ReturnType<typeof accountDisplay>,
) {
  if (q.voucher) {
    try {
      return JSON.parse(q.voucher).slice(-2).filter(Boolean).join('-')
    } catch {
      return q.voucher
    }
  }
  const aux =
    displayDims(q.aux) || q.dimFilters?.map(([k, v]) => v || k).join('、')
  return (
    (aux ||
      account.name(q.code, subject) ||
      q.code ||
      q.number ||
      q.search ||
      '') +
    (aux || q.code || q.number || q.search ? ' · ' : '') +
    (pages[q.page] ?? q.page)
  )
}
export function Workspace({
  demo,
  display,
}: {
  demo: () => void
  display: ReturnType<typeof useSettings>
}) {
  const [small, collapse] = useState(false)
  const [creating, setCreating] = useState(false)
  const [batchDirs, setBatchDirs] = useState<{
    source: string
    parent: string
  }>()
  const [folder, setFolder] = useState('')
  const [selecting, picker] = useState(false)
  const [panel, operations] = useState<number>()
  useEffect(() => {
    if (panel === undefined) return
    const esc = (e: KeyboardEvent) => {
      if (e.key === 'Escape') operations(undefined)
    }
    window.addEventListener('keydown', esc)
    return () => window.removeEventListener('keydown', esc)
  }, [panel])
  // 账龄视图刷新由账龄专用事件在下方按账套路径处理，不再全局转发旧刷新事件。
  function chooseFolder() {
    run(async () => {
      const dir = await call<string | null>('chooseFolder')
      if (dir) {
        setFolder(dir)
        picker(true)
      }
    }, '选择存放已有账套的文件夹')
  }
  const batchButton = (primary = false) => (
    <button
      className={primary ? 'primary' : undefined}
      onClick={() =>
        run(async () => {
          const dirs = await call<{ source: string; parent: string } | null>(
            'bulkSource',
          )
          if (dirs) setBatchDirs(dirs)
        }, '选择账表总目录')
      }
    >
      批量生成账套
    </button>
  )
  const [guide, setGuide] = useState(false)
  const { prefs, dialog, show, themeButton } = display

  const [book, setBook] = useState<Book>()
  const [tabs, setTabs] = useState<Sheet[]>([]),
    [active, activate] = useState(''),
    [closed, remember] = useState<Sheet>()
  const [focus, toggle] = useState(false),
    [other, pair] = useState('')
  const [original, setOriginal] = useState<{ id?: number; line?: number }>()
  const current = tabs.find((t) => t.id === active)
  const [settings, configure] = useState(false)
  const [busy, setBusy] = useState(''),
    [error, err] = useState(''),
    [message, msg] = useState('')
  const [cards, showCards] = useState<Card[]>(),
    [importError, setImportError] = useState<string>(),
    [trial, setTrial] = useState<Trial>(),
    [history, templates] = useState<History>()
  const [agingTick, setAgingTick] = useState(0)
  const agingSeen = useRef(false)
  const hasAgingView = tabs.some((t) =>
    ['账龄分析', '余额来源', '账龄核实记录'].includes(t.stage),
  )
  if (hasAgingView) agingSeen.current = true
  const agingSubscribed = hasAgingView || agingSeen.current
  // 只在打开过账龄视图的窗口订阅账龄专用事件：按账套路径过滤，轻量刷新账龄页，
  // 不调用 info、不重刷其他页面；未用过账龄的账套不注册事件监听。
  useEffect(() => {
    if (!('__TAURI_INTERNALS__' in window) || !agingSubscribed) return
    let stop = false
    const offs: (() => void)[] = []
    const path = book?.path ?? ''
    const bind = (name: string, handle: (payload: any) => void) => {
      void listen<any>(name, (event) => handle(event.payload))
        .then((fn) => {
          if (stop) fn()
          else offs.push(fn)
        })
        .catch(() => {})
    }
    bind('aging-changed', (payload) => {
      if (payload?.path && path && payload.path !== path) return
      setAgingTick((n) => n + 1)
    })
    bind('aging-warning', (payload) => {
      if (payload?.path && path && payload.path !== path) return
      if (payload?.message) msg(String(payload.message))
    })
    return () => {
      stop = true
      offs.forEach((fn) => fn())
    }
  }, [agingSubscribed, book?.path])
  function run(fn: () => Promise<void>, title = '正在处理…') {
    err('')
    setBusy(title)
    void fn()
      .catch((e) =>
        String(e).includes('其他窗口') ? msg(String(e)) : err(String(e)),
      )
      .finally(() => setBusy(''))
  }

  function select(id: string) {
    if (other === id) pair(active)
    activate(id)
  }
  function add(t: Sheet) {
    setTabs((old) => [...old, t])
    select(t.id)
  }
  function navigate(name: string, force = false) {
    const prev = tabs.find(
      (t) => (t.stage ? t.initial : t.view.q.page) === name,
    )
    if (!force && prev) return select(prev.id)
    const t = makeTab(name)
    if (current && !t.stage) {
      t.view.q.from = current.view.q.from
      t.view.q.to = current.view.q.to
    }
    add(t)
  }
  function act(id: string, action: Action) {
    const tab = tabs.find((t) => t.id === id)
    if (action === '恢复' && closed) {
      add(closed)
      remember(undefined)
      return
    }
    if (!tab) return
    if (action === '切换') return select(id)
    if (action === '复制')
      return add({
        ...structuredClone(tab),
        id: crypto.randomUUID(),
        pinned: false,
      })
    if (action === '固定')
      return setTabs((old) =>
        old
          .map((t) => (t === tab ? { ...t, pinned: !t.pinned } : t))
          .sort((a, b) => Number(b.pinned) - Number(a.pinned)),
      )
    const keep = tabs.filter(
      (t) => t.pinned || (action === '关闭' ? t.id !== id : t.id === id),
    )
    if (keep.length === tabs.length) return
    remember(tabs.filter((t) => !keep.includes(t)).at(-1))
    if (!keep.length) keep.push(makeTab('余额'))
    setTabs(keep)
    if (!keep.some((t) => t.id === active)) activate(keep.at(-1)!.id)
    pair('')
  }
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (document.querySelector('.veil,dialog[open]')) return
      if (e.key === 'F11') toggle((x) => !x)
      else if (e.ctrlKey && e.key.toLowerCase() === 'w') act(active, '关闭')
      else if (e.ctrlKey && e.key === 'Tab' && tabs.length)
        select(
          tabs[
            (tabs.findIndex((t) => t.id === active) +
              (e.shiftKey ? -1 : 1) +
              tabs.length) %
              tabs.length
          ].id,
        )
      else return
      e.preventDefault()
    }
    window.addEventListener('keydown', key)
    return () => window.removeEventListener('keydown', key)
  })
  useEffect(() => {
    if (!book) return
    const refreshBook = (event: Event) => {
      if (event instanceof CustomEvent && event.detail?.pending != null) {
        const { revision } = event.detail
        if (revision > book.revision) {
          setBook({ ...book, revision })
        }
        return
      }
      void call<Book>('info')
        .then((next) => {
          if (next?.path === book.path) setBook(next)
        })
        .catch((e) => err(String(e)))
    }
    window.addEventListener('ledger-revision', refreshBook)
    return () => window.removeEventListener('ledger-revision', refreshBook)
  }, [book])
  async function manage(op: string, args?: object) {
    const b = await call<Book | null>(op, args)
    if (!b && op !== 'close') return
    if (
      (op === 'open' || op === 'folderOpen') &&
      book &&
      b?.revision === book.revision
    )
      return
    const tab = makeTab(b?.journalOnly ? '序时账' : '余额')
    setTabs(b?.periods.length ? [tab] : [])
    activate(tab.id)
    remember(undefined)
    pair('')
    toggle(false)
    setBook(b ?? undefined)
    msg('')
    setOriginal(b?.hasSources && !b.periods.length ? {} : undefined)
    if (op === 'new') {
      setCreating(false)
      collapse(false)
    }
  }
  useEffect(() => {
    if ('__TAURI_INTERNALS__' in window)
      run(async () => {
        try {
          await manage('startup')
        } catch (e) {
          msg(String(e))
        }
        setFolder((await call<string>('bookFolder')) || '')
      })
  }, [])
  async function finish(
    key: string,
    auto?: boolean,
    rules?: Record<string, string>,
  ) {
    const done = await call<{ agingWarning?: string }>('commit', {
      key,
      auto,
      rules,
    })
    showCards(undefined)
    setTrial(undefined)
    templates(undefined)

    await manage('info')
    if (done?.agingWarning) msg(done.agingWarning)
  }
  async function pick(force = false, ids?: number[]) {
    const list = await call<Card[] | null>(ids ? 'reload' : 'pick', { ids })
    if (!list) return
    templates(undefined)
    const next = await review(list)
    if (next.trial?.direct && !force && !ids) return await finish('更新')
    setTrial(next.trial)
    setImportError(next.error)
    showCards(next.cards)
  }
  async function getTemplates() {
    templates(await call<History>('history'))
  }
  const button = (label: string, op: string) => (
    <button onClick={() => run(() => manage(op))}>{label}</button>
  )
  return (
    <Display.Provider value={prefs}>
      <BookAccounts book={book}>
        <div
          className="shell real"
          data-theme={prefs.主题}
          style={{ fontFamily: prefs.字体, fontSize: +prefs.字号 }}
        >
          {dialog}
          <TabBar
            name={
              book?.org ||
              book?.book ||
              book?.path.split('\\').at(-1) ||
              '超级小账套'
            }
            items={tabs}
            active={active}
            act={act}
            compare={!!other}
            focus={focus}
            toggle={() => toggle(!focus)}
            theme={themeButton}
            restore={!!closed}
            split={() =>
              pair(other ? '' : (tabs.find((t) => t.id !== active)?.id ?? ''))
            }
            selectBook={() => picker(true)}
          />
          {selecting && (
            <BookList
              folder={folder}
              close={() => picker(false)}
              open={(file, separate) => {
                picker(false)
                run(async () => {
                  try {
                    if (separate) await call('newWindow', { file })
                    else await manage('folderOpen', { file })
                  } catch (e) {
                    msg(String(e))
                  }
                })
              }}
            />
          )}
          {panel !== undefined && (
            <div className="dismiss" onClick={() => operations(undefined)}>
              <div
                className="popup book-actions"
                style={{ left: panel + 4, top: 40 }}
              >
                <strong>账套文件</strong>
                <button onClick={() => setCreating(true)}>新建账套</button>
                {button('打开账套', 'open')}
                {batchButton()}
                <button onClick={chooseFolder}>
                  {folder ? '更换文件夹' : '打开文件夹'}
                </button>
                {book && (
                  <>
                    <button
                      onClick={() =>
                        run(async () => {
                          const path = await call<string>('pack')
                          if (path) msg('已另存至 ' + path)
                        })
                      }
                    >
                      另存完整账套
                    </button>
                    {button('关闭账套', 'close')}
                  </>
                )}
                {book && (
                  <>
                    <strong title={book.path}>当前账套</strong>
                    <button onClick={() => setGuide(true)}>导入账簿</button>
                    {book.hasSources && (
                      <button onClick={() => setOriginal({})}>原表查阅</button>
                    )}
                    <HelpButton
                      label="导入前强制预览"
                      onClick={() => run(() => pick(true))}
                    />
                    <HelpButton
                      label="导入结构映射"
                      onClick={() => run(getTemplates)}
                    />
                    <HelpButton
                      label="单位与辅助维度"
                      onClick={() => configure(true)}
                    />
                  </>
                )}
                <strong>其他</strong>
                {closed && (
                  <button onClick={() => act(active, '恢复')}>
                    恢复刚关闭页签
                  </button>
                )}
                <button
                  onClick={() =>
                    run(async () => {
                      await manage('close')
                      demo()
                    })
                  }
                >
                  性能演示
                </button>
              </div>
            </div>
          )}
          <div className="desk">
            {!focus && (
              <Sidebar
                small={
                  small ||
                  !!(current?.view.q.page === '明细' && current.view.q.tree)
                }
                fold={() => collapse(!small)}
                current={
                  current?.stage
                    ? current.initial
                    : (current?.view.q.page ?? '')
                }
                open={navigate}
                ready={!!book?.periods.length}
                profit={book?.profitTitle || '利润表'}
                settings={() => show(true)}
                operations={operations}
              />
            )}
            {!book ? (
              <div className="welcome">
                <div className="eyebrow">超级小账套</div>
                <h1>打开账套，开始查账</h1>
                <p>
                  有原始账表，可新建账套后导入，也可批量生成多家账套。
                  <br />
                  已有账套文件，可单独打开，或选择文件夹后从左上角切换公司。
                </p>
                <div className="home-actions">
                  <button className="primary" onClick={() => setCreating(true)}>
                    新建账套
                  </button>
                  {button('打开账套', 'open')}
                  {batchButton(true)}
                  <button onClick={chooseFolder}>打开文件夹</button>
                </div>
                {folder && (
                  <button
                    className="last-folder"
                    title={folder}
                    onClick={() => picker(true)}
                  >
                    上次文件夹　{folder.split('\\').pop() || folder}
                  </button>
                )}
              </div>
            ) : !book.periods.length ? (
              <div className="welcome empty-book">
                <h1>
                  {book.hasSources ? '已保存原始工作表' : '当前账套还是空的'}
                </h1>
                {book.hasSources && (
                  <button onClick={() => setOriginal({})}>原表查阅</button>
                )}
                <p>
                  下一步请导入客户的科目余额表和序时账。辅助账可以一起导入，也可以稍后补导。
                </p>
                <button className="primary" onClick={() => setGuide(true)}>
                  导入账簿
                </button>
              </div>
            ) : (
              tabs.map((tab) => {
                const visible = active === tab.id || other === tab.id
                return (
                  <main
                    key={tab.id}
                    hidden={!visible}
                    className={tab.id === active ? 'front' : ''}
                    onPointerDownCapture={() => {
                      if (tab.id !== active) select(tab.id)
                    }}
                  >
                    <Pane
                      templates={() => run(getTemplates)}
                      importPreview={() => run(() => pick(true))}
                      openOriginal={(id, line) => setOriginal({ id, line })}
                      focusMode={focus}
                      compare={!!other && visible}
                      tab={tab}
                      active={tab.id === active}
                      visible={visible}
                      book={book}
                      agingTick={agingTick}
                      setBook={setBook}
                      close={() => act(tab.id, '关闭')}
                      add={add}
                      updateTab={(patch) =>
                        setTabs((old) =>
                          old.map((t) =>
                            t.id === tab.id ? { ...t, ...patch } : t,
                          ),
                        )
                      }
                      backTo={(id) =>
                        tabs.some((t) => t.id === id) && select(id)
                      }
                      openSource={(payload) => {
                        // 首次双击新开余额来源页签，再查另一笔更新同一页签，避免开一排重复标签。
                        const json = JSON.stringify(payload)
                        const prev = tabs.find(
                          (t) => t.initial === '余额来源' && t.origin === tab.id,
                        )
                        if (prev) {
                          setTabs((old) =>
                            old.map((t) =>
                              t.id === prev.id
                                ? {
                                    ...t,
                                    view: {
                                      ...t.view,
                                      q: { ...t.view.q, search: json },
                                    },
                                  }
                                : t,
                            ),
                          )
                          select(prev.id)
                        } else {
                          const next = makeTab('余额来源')
                          next.origin = tab.id
                          next.view.q.search = json
                          add(next)
                        }
                      }}
                      closeSource={() => {
                        const src = tabs.find(
                          (t) => t.initial === '余额来源' && t.origin === tab.id,
                        )
                        if (src) act(src.id, '关闭')
                      }}
                      openTab={(name) => {
                        const prev = tabs.find((t) => t.initial === name)
                        if (prev) select(prev.id)
                        else add(makeTab(name))
                      }}
                      sourcePayload={
                        tab.initial === '余额来源'
                          ? tab.view.q.search
                          : undefined
                      }
                    />
                  </main>
                )
              })
            )}
          </div>
          {message ? (
            <div className="busy">
              {message}
              <button onClick={() => msg('')}>知道了</button>
            </div>
          ) : null}
          {batchDirs && (
            <BatchBooks
              {...batchDirs}
              close={() => setBatchDirs(undefined)}
              open={(index) => manage('bulkOpen', { index })}
            />
          )}
          {creating && (
            <NewBook
              create={(dir, name) => manage('new', { dir, name })}
              cancel={() => setCreating(false)}
            />
          )}
          {guide && (
            <dialog
              ref={(el) => el?.showModal()}
              className="pop new-book"
              aria-labelledby="guide-title"
              onCancel={() => setGuide(false)}
            >
              <form
                onSubmit={(e) => {
                  e.preventDefault()
                  setGuide(false)
                  run(() => pick(), '正在读取账表…')
                }}
              >
                <strong id="guide-title">导入账簿</strong>
                <p>
                  请选择<b>同一家公司、同一本账</b>
                  的表格。请按原表选择要导入的工作表。
                </p>
                <p>
                  按住 Ctrl 可同时选中<b>科目余额表</b>和<b>序时账</b>。
                  如果客户还给了辅助余额表或辅助明细账，也可以一起选。没给就先导前两张，以后随时可以补导。
                </p>
                <small>
                  序时账按日期查阅，余额表可只列年度或保留原表，无需补填截止月。支持
                  Excel（.xlsx / .xlsm / .xlsb / .xls）和 .csv 文件。
                </small>
                <div>
                  <button type="button" onClick={() => setGuide(false)}>
                    取消
                  </button>
                  <button className="primary" autoFocus>
                    选择账簿文件
                  </button>
                </div>
              </form>
            </dialog>
          )}
          {cards && (
            <div className="veil">
              <ImportPanel
                key={trial ? 'ready' : 'draft'}
                initial={cards}
                initialError={importError}
                trial={trial}
                run={run}
                finish={finish}
                close={() =>
                  run(async () => {
                    await call('discard')
                    showCards(undefined)
                    setTrial(undefined)
                    err('')
                  })
                }
              />
            </div>
          )}
          {history && (
            <div className="veil">
              <Templates
                data={history}
                run={run}
                refresh={getTemplates}
                reload={(ids) => pick(true, ids)}
                close={() => templates(undefined)}
              />
            </div>
          )}
          {original && book && (
            <OriginalSheet
              initial={original}
              close={() => setOriginal(undefined)}
            />
          )}
          {settings && (
            <div className="veil">
              <form
                className="pop account-settings"
                onInvalid={(e) => {
                  const field = e.target as HTMLInputElement
                  field.setCustomValidity('这里需要填写' + field.name)
                }}
                onInput={(e) =>
                  (e.target as HTMLInputElement).setCustomValidity('')
                }
                onSubmit={(e) => {
                  e.preventDefault()
                  const form = new FormData(e.currentTarget)
                  const data = {
                    ...Object.fromEntries(form),
                    estimate: form.has('estimate'),
                  }
                  run(async () => {
                    const next = await call<Book & { agingWarning?: string }>(
                      'config',
                      data,
                    )
                    setBook(next)
                    configure(false)
                    if (next?.agingWarning) msg(next.agingWarning)
                  })
                }}
              >
                <h3>账套归属与辅助主维度</h3>
                <p className="pair">
                  <label>
                    单位（必填）
                    <input
                      required
                      name="单位"
                      placeholder="单位"
                      defaultValue={book?.org}
                    />
                  </label>
                  <label>
                    账簿（必填）
                    <input
                      required
                      name="账簿"
                      placeholder="账簿"
                      defaultValue={book?.book}
                    />
                  </label>
                </p>
                <label className="estimate-switch" title={estimateHelp}>
                  <input
                    type="checkbox"
                    name="estimate"
                    defaultChecked={book?.estimate}
                  />
                  {estimateLabel}
                </label>
                <p>{estimateHelp}</p>
                <Dimensions inline />
                <button className="primary">保存</button>{' '}
                <button type="button" onClick={() => configure(false)}>
                  取消
                </button>
              </form>
            </div>
          )}
          {busy && (
            <div className="busy" role="status">
              {busy}
            </div>
          )}
          {error && (
            <div className="error" role="alert">
              {error} <button onClick={() => err('')}>知道了</button>
            </div>
          )}
        </div>
      </BookAccounts>
    </Display.Provider>
  )
}

export async function readPage(
  tabId: string,
  epoch: number | undefined,
  index: number,
) {
  const data = await call<
    | string[][]
    | {
        rows: ({ cells: string[]; rowMeta?: object } & Record<
          string,
          unknown
        >)[]
      }
  >('page', { tabId, epoch, index })
  if (Array.isArray(data)) return data as RecordRow[]
  return data.rows.map(
    ({ cells, rowMeta, ...meta }) =>
      Object.assign(cells, rowMeta, meta) as RecordRow,
  )
}
export async function readAll(tabId: string, info: Info) {
  const rows: RecordRow[] = []
  for (let i = 0; i < info.count; i += 512)
    rows.push(...(await readPage(tabId, info.epoch, i)))
  return rows
}
// 每次换账或重导只加载一次目录，迟到的旧请求不能覆盖新账套。
function BookAccounts({
  book,
  children,
}: {
  book?: Book
  children: React.ReactNode
}) {
  const [loaded, setLoaded] = useState<{
    path: string
    revision: number
    account: ReturnType<typeof accountDisplay>
  }>()
  const [error, warn] = useState('')
  const empty = useAccounts()
  useEffect(() => {
    let live = true
    warn('')
    if (!book) {
      setLoaded(undefined)
      return
    }
    const { path, revision } = book
    call<[string, string][]>('accountNames')
      .then((rows) => {
        if (!live) return
        const account = accountDisplay(
          buildAccountHierarchy(rows.map(([code, name]) => ({ code, name }))),
        )
        setLoaded({ path, revision, account })
      })
      .catch((e) => {
        if (live) warn(String(e))
      })
    return () => {
      live = false
    }
  }, [book?.path, book?.revision])
  const current =
    loaded && loaded.path === book?.path && loaded.revision === book?.revision
  return (
    <AccountContext.Provider value={current ? loaded.account : empty}>
      {children}
      {error && (
        <div className="error" role="alert">
          科目目录读取失败，暂时显示原名。{error}
        </div>
      )}
    </AccountContext.Provider>
  )
}
type SelectionStat = {
  count: number
  numbers: number
  amount4: { numbers: number; sum: string; min: string; max: string } | null
}

function SelectionBar({ stat, pending }: { stat: SelectionStat; pending: boolean }) {
  const prefs = useDisplay()
  const [feedback, setFeedback] = useState<{ stat: SelectionStat; text: string }>()
  useEffect(() => {
    if (!feedback) return
    const timer = setTimeout(() => setFeedback(undefined), 1500)
    return () => clearTimeout(timer)
  }, [feedback])
  const { count, numbers, amount4 } = stat
  const format = (raw: string) => amountText(raw, { ...prefs, 零值: '数字' })
  const sum = BigInt(amount4?.sum ?? 0)
  const raw = decimal4(sum)
  const n = BigInt(amount4?.numbers ?? 0)
  const average = n ? (sum + (sum < 0n ? -n : n) / 2n) / n : 0n
  const label = feedback?.stat === stat ? feedback.text : '求和'
  async function copySum() {
    try {
      await writeTable(raw)
      setFeedback({ stat, text: '已复制' })
    } catch {
      setFeedback({ stat, text: '复制失败' })
    }
  }
  return (
    <div className="selection-bar" aria-label="选区统计" role="group" aria-busy={pending}>
      <div className="selection-count">
        <span>计数 <b>{count.toLocaleString()}</b></span>
        {numbers > 0
          ? <span>数值计数 <b>{numbers.toLocaleString()}</b></span>
          : <span>{pending ? '计算中' : '无数值'}</span>}
      </div>
      {amount4 && (
        <>
          {numbers !== amount4.numbers && <span>仅统计金额</span>}
          <div className="selection-values">
            <span>最小 <b>{format(decimal4(BigInt(amount4.min)))}</b></span>
            <span>最大 <b>{format(decimal4(BigInt(amount4.max)))}</b></span>
            <span>平均 <b>{format(decimal4(average))}</b></span>
          </div>
          <button
            type="button"
            title={pending ? undefined : `点击复制 ${raw} 元`}
            disabled={pending}
            onMouseDown={(e) => e.preventDefault()}
            onClick={copySum}
          >
            <span role="status">{pending ? '计算中' : label}</span>
            <strong>{format(raw)}</strong>
            {prefs.金额单位}
          </button>
        </>
      )}
    </div>
  )
}

function Pane({
  templates,
  importPreview,
  openOriginal,
  focusMode,
  compare,
  tab,
  active,
  visible,
  book,
  agingTick = 0,
  setBook,
  updateTab,
  add,
  close,
  backTo,
  openSource,
  closeSource,
  openTab,
  sourcePayload,
}: {
  templates: () => void
  importPreview: () => void
  openOriginal: (id?: number, line?: number) => void
  focusMode: boolean
  compare: boolean
  tab: Sheet
  active: boolean
  visible: boolean
  book: Book
  agingTick?: number
  setBook: (b: Book) => void
  updateTab: (patch: Partial<Sheet>) => void
  add: (t: Sheet) => void
  close: () => void
  backTo: (id: string) => void
  openSource: (payload: object) => void
  closeSource: () => void
  openTab: (name: string) => void
  sourcePayload?: string
}) {
  const prefs = useDisplay(),
    tabId = tab.id,
    stage = tab.stage
  const [info, setInfo] = useState<Info>(),
    [view, setView] = useState(tab.view),
    [stack, back] = useState(tab.stack)
  const [more, showMore] = useState(false),
    [paths, showPaths] = useState(false)
  const root = useRef<HTMLDivElement>(null)
  const fmt = (x?: number | null) => (x == null ? '—' : amountText(x, prefs))
  const [override, adjust] = useState<boolean>()
  const [range, setRange] = useState<[number, number] | undefined>(tab.range)
  const Panel = stage === '财务分析' ? Finance : Stage
  const { q, rects } = view,
    page = q.page,
    epoch = info?.epoch
  const [busy, setBusy] = useState(''),
    [error, err] = useState(''),
    [message, msg] = useState(''),
    [zoom, scale] = useState(tab.zoom)
  const [stat, stats] = useState<SelectionStat & { rects: Rect[] }>(),
    [source, locate] = useState<Source>()
  const [mode, scope] = useState('全部筛选结果'),
    [job, task] = useState(''),
    [large, warn] = useState<number>(),
    [markVersion, refresh] = useState(0)
  const composing = useRef(false),
    ticket = useRef(0),
    cancel = useRef(false),
    timer = useRef(0),
    selection = useRef<Rect[]>([])
  const [accounts, setAccounts] = useState<Account[]>([])
  const catalogRevision = useRef<number | undefined>(undefined)
  const account = useAccounts()
  useEffect(() => {
    setAccounts([])
    catalogRevision.current = undefined
  }, [book.path, book.revision])
  const cross = page === '跨科目汇总'
  const auxiliary = page.startsWith('辅助') || cross
  const journal = ['序时账', '明细', '辅助明细'].includes(page)
  const isBalance = page === '余额' || page === '辅助余额'
  const selectionEnabled = !stage && (isBalance || journal || cross)
  const lastStats = useRef(0)
  function run(fn: () => Promise<void>, title = '正在处理…') {
    err('')
    setBusy(title)
    void fn()
      .catch((e) => err(String(e)))
      .finally(() => setBusy(''))
  }
  async function load(next: View, keepRows = false) {
    clearTimeout(timer.current)
    const n = ++ticket.current
    setView(next)
    selection.current = next.rects
    stats(undefined)
    if (!keepRows) setInfo(undefined)
    msg('')
    let query = next.q
    const catalog =
      query.page === '凭证'
        ? await directory(query.voucher, {}, false, !!next.origin)
        : undefined
    if (n !== ticket.current) return
    if (catalog && catalog.current.v !== query.voucher) {
      query = { ...query, voucher: catalog.current.v }
      setView({ ...next, q: query })
    }
    let accountList = accounts
    if (
      ['序时账', '明细', '辅助明细', '辅助余额', '跨科目汇总'].includes(
        query.page,
      ) &&
      (catalogRevision.current !== book.revision ||
        !accounts.length ||
        (!info && query.page === '明细' && !q.code))
    ) {
      const id = tabId + '-accounts'
      const catalog = await call<Info>('query', {
        tabId: id,
        q: { page: '余额', level: 99 },
      })
      if (n !== ticket.current) return
      const list = (await readAll(id, catalog)).map((r) => ({
        code: r[catalog.colKeys!.indexOf('code')],
        name: r[catalog.colKeys!.indexOf('name')],
        level: +r[catalog.colKeys!.indexOf('level')],
        dims: r.auxDims,
        leaf: !r.hasChildren,
      }))
      if (n !== ticket.current) return
      catalogRevision.current = book.revision
      accountList = list
      setAccounts(list)
    }
    const excludes: string[] = []
    const include = query.include
      ?.replace(/(^|\s)[!！]([^\s]+)/g, (_, space, word) => {
        excludes.push(word)
        return space
      })
      .trim()
    const dimKeys = query.optional
      ?.filter((k) => k.startsWith('dim:'))
      .map((k) => k.slice(4))
    const isCross = query.page === '跨科目汇总'
    const sourceQuery = {
      ...query,
      include,
      excludes,
      dimKeys,
      balanceMode:
        query.balanceMode === '辅助汇总' &&
        ['余额', '辅助余额'].includes(query.page)
          ? '辅助汇总'
          : book.estimate && query.balanceMode === '推算'
            ? '推算'
            : '原表',
      runningBalance: !!query.runningBalance,
    }
    const data = isCross
      ? await crossSummary(query, n)
      : await call<Info>('query', {
          tabId: catalog ? tabId + '-paper' : tabId,
          q: sourceQuery,
        })
    if (n !== ticket.current) return
    data.sourceQuery = sourceQuery
    if (catalog) {
      data.directory = catalog
      data.rows = await readAll(tabId + '-paper', data)
      if (n !== ticket.current) return
      if (data.rows[0]?.[data.colKeys!.indexOf('voucherMark')] === '☑') {
        const id = tabId + '-marks'
        const marks = await call<Info>('query', {
          tabId: id,
          q: { page: '凭证清单', direct: true, number: catalog.current.no },
        })
        if (n !== ticket.current) return
        const mark = (await readAll(id, marks)).find(
          (r) => r.rowId === query.voucher,
        )
        data.remark = mark?.note
        data.tag = mark?.tag
      }
    }

    if (query.page === '明细' && query.unassigned) {
      data.note = '仅列未挂该维度的主账分录，按凭证日期查阅'
    } else if (query.page === '明细' && query.monthly)
      data.rows = monthlyRows(
        await readAll(tabId, data),
        data,
        journalFields(query, accountList),
        query,
      )
    if (n !== ticket.current) return
    if (next.q.page === '余额')
      Object.assign(
        data,
        await balanceRows(
          { ...next.q, balanceRangeKey: data.balanceRange?.key },
          data.colKeys!,
          await readAll(tabId, data),
        ),
      )
    if (n !== ticket.current) return
    data.nav = next.nav
    setInfo(data)
    if (next.origin && !next.nav)
      void voucherNav(next.origin)
        .then(({ nav, origin }) => {
          if (n === ticket.current) {
            setInfo({ ...data, nav })
            setView((v) => ({ ...v, origin, nav }))
          }
        })
        .catch((e) => {
          if (n === ticket.current) err(String(e))
        })
    scope(next.rects.length ? '选区' : '全部筛选结果')
  }
  function go(next: View, keepRows = false) {
    const id = ticket.current + 1
    err('')
    if (!keepRows) setBusy('正在查询…')
    void load(next, keepRows)
      .catch((e) => {
        if (ticket.current !== id) return
        if (keepRows) setInfo(undefined)
        err(String(e))
      })
      .finally(() => {
        if (ticket.current === id) setBusy('')
      })
  }
  function update(patch: Partial<Filter>, delay = false) {
    if (patch.from !== undefined || patch.to !== undefined)
      patch.balanceRangeKey = undefined
    if (patch.code !== undefined && patch.code !== q.code) {
      patch.unassigned = undefined
      patch.codes = undefined
    }
    if (patch.sort?.length && q.monthly) patch.monthly = false
    if (patch.aux !== undefined && patch.exactAux === undefined)
      patch.exactAux = false
    if (patch.aux !== undefined && !patch.auxKeys) patch.auxKeys = []
    if (patch.aux !== undefined && !patch.auxPeriodKeys)
      patch.auxPeriodKeys = []
    if (patch.aux !== undefined && !patch.businessOnly)
      patch.businessOnly = false
    if (patch.optional || patch.splitAccount !== undefined) patch.sort = []
    const next = fresh({ ...q, ...patch })
    next.subject =
      next.q.code === q.code
        ? view.subject
        : accounts.find((a) => a.code === next.q.code)?.name
    if (
      page === '余额' &&
      (patch.expand || (patch.auxOpen && !patch.levelMode))
    )
      next.position = { ...view.position }
    if (patch.sort)
      next.q.sortKeys = info?.colKeys
        ? patch.sort.map(([j, desc]) => [
            shown[j] === 'account' ? 'code' : shown[j],
            desc,
          ])
        : []
    ticket.current++
    setView(next)
    clearTimeout(timer.current)
    if (composing.current) return
    if (delay) timer.current = window.setTimeout(() => go(next), 400)
    else go(next, page === '余额' && !!patch.custom && !!(patch.expand || patch.auxOpen))
  }

  useLayoutEffect(() => {
    updateTab({
      view,
      stack,
      zoom,
      range,
      title: stage ? tab.title : caption(view, account),
    })
  }, [view, stack, zoom, range, account])
  useEffect(() => {
    if (stage) return
    if (!visible) {
      setInfo(undefined)
      return
    }
    go(view)
    return () => {
      clearTimeout(timer.current)
      ticket.current++
    }
  }, [visible, book.path, book.revision])
  useEffect(() => {
    if (!active) return
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        if (source) locate(undefined)
        else if (large) warn(undefined)
        else if (paths) showPaths(false)
        else if (more) showMore(false)
        else return
      } else if (document.querySelector('.veil,dialog[open]')) return
      else if (e.altKey && e.key === 'ArrowLeft') previous()
      else if (e.key === 'F5' && !stage) go(view)
      else if (e.ctrlKey && e.key.toLowerCase() === 'f')
        root.current
          ?.querySelector<HTMLInputElement>('input[placeholder]')
          ?.focus()
      else return
      e.preventDefault()
    }
    window.addEventListener('keydown', key)
    return () => window.removeEventListener('keydown', key)
  })
  function navigate(
    name: string,
    params?: Partial<Filter>,
    subject?: string,
    origin?: Origin,
  ) {
    const next = fresh({
      ...blank,
      from: q.from,
      to: q.to,
      page: name,
      ...params,
    })
    next.origin = origin
    next.subject = subject
    if (tab.pinned || stage) {
      add({ ...makeTab(name, next), origin: tabId })
      return
    }
    back([...stack, { ...view, rects: selection.current }])
    go(next)
  }
  function previous(index = stack.length - 1) {
    showPaths(false)
    if (stack[index]) {
      back(stack.slice(0, index))
      go(stack[index])
    } else if (tab.origin) backTo(tab.origin)
  }
  const fields = info?.colKeys ?? info?.cols ?? []
  const shown = isBalance
    ? balanceFields(q)
    : journal
      ? journalFields(q, accounts)
      : fields
  const names = shown.map(
    (k) =>
      (isBalance && balanceNames[k]) ||
      (journal && journalNames[k]) ||
      info?.cols[fields.indexOf(k)] ||
      k,
  )
  function mapped(forStats = false) {
    if (shown === fields) return rects
    return rects.flatMap(([a, b, c, d]) => {
      const rows = info?.rows
        ?.slice(a, c + 1)
        .flatMap((r) => (r.index == null ? [] : [r.index]))
      if (rows && !rows.length) return []
      const mapped: Rect[] = []
      // 合并显示的会计科目只计一格，复制和导出仍保留编码、名称两列。
      const accountKeys = forStats ? ['code'] : ['code', 'name']
      for (const k of shown.slice(b, d + 1).flatMap((k) => k === 'account' ? accountKeys : [k])) {
        const j = fields.indexOf(k),
          last = mapped.at(-1)
        if (last && last[3] + 1 === j) last[3] = j
        else mapped.push([rows?.[0] ?? a, j, rows?.at(-1) ?? c, j])
      }
      return mapped
    })
  }
  const amountKeys = [
    'opening',
    'closing',
    'dr',
    'cr',
    'running',
    'openingDr',
    'openingCr',
    'closingDr',
    'closingCr',
  ]
  function localSelection(all = false, exporting = false) {
    const columns = shown
      .map((_, j) => j)
      .filter((j) => all || rects.some(([, b, , d]) => b <= j && j <= d))
    let sum = 0n,
      count = 0,
      numbers = 0,
      min: bigint | undefined,
      max: bigint | undefined
    const lines: string[][] = []
    info?.rows?.forEach((r, i) => {
      const skip = r.rowKind === 'gap' || r.rowKind === 'subtotal'
      if (exporting && skip) return
      const ranges = rects.filter(([a, , c]) => a <= i && i <= c)
      if (!all && !ranges.length) return
      lines.push(
        columns.map((j) => {
          if (!all && !ranges.some(([, b, , d]) => b <= j && j <= d)) return ''
          if (r[j]) count++
          if (!skip && amountKeys.includes(shown[j]) && r[j]) {
            const value = units4(r[j])
            sum += value
            if (min == null || min > value) min = value
            if (max == null || max < value) max = value
            numbers++
          }
          return r[j] ?? ''
        }),
      )
    })
    return {
      columns,
      lines,
      stat: {
        count,
        numbers,
        amount4: min == null || max == null
          ? null
          : { numbers, sum: String(sum), min: String(min), max: String(max) },
      },
    }
  }
  useLayoutEffect(() => {
    if (!selectionEnabled || !visible || !epoch || !rects.length) {
      stats(undefined)
      return
    }
    if (info?.rows) {
      stats({ ...localSelection().stat, rects })
      return
    }
    let active = true
    // 连续拖选时定期更新，避免一直等到松开鼠标。
    const id = setTimeout(() => {
      lastStats.current = performance.now()
      void call<SelectionStat>('stats', {
        tabId,
        epoch,
        rects: mapped(true),
      })
        .then((x) => {
          if (active) stats({ ...x, rects })
        })
        .catch((e) => {
          if (!active) return
          stats(undefined)
          err(String(e))
        })
    }, Math.max(0, lastStats.current + 80 - performance.now()))
    return () => {
      active = false
      clearTimeout(id)
    }
  }, [rects, epoch, visible, selectionEnabled])
  function openVoucher(key: string, record: RecordRow) {
    if (!journal || !info) {
      if (page !== '凭证') navigate('凭证', { voucher: key })
      return
    }
    const source = record.markKey ?? record.rowId
    navigate(
      '凭证',
      { voucher: key },
      undefined,
      source
        ? {
            tabId,
            epoch: info.epoch,
            key,
            source,
            scope: 'filter',
            query: info.sourceQuery ?? q,
          }
        : undefined,
    )
  }
  function markVoucher(note?: string, tag?: string) {
    run(async () => {
      await call('mark', {
        tabId: tabId + '-paper',
        epoch,
        kind: '凭证',
        key: q.voucher,
        note,
        tag,
      })
      await load(view)
    })
  }

  function context(row: RecordRow, col: number): Actions {
    if (row.rowKind === 'gap' || row.rowKind === 'subtotal') return {}
    const r = row.raw ?? row,
      j = fields.indexOf(shown[col])
    const get = (key: string, legacy: string) =>
      r[fields.indexOf(info?.colKeys ? key : legacy)]
    const voucher =
      r.voucherKey ??
      get('voucherKey', '凭证标识') ??
      (info?.lines ? r[info.cols.length + 1] : undefined)
    const id =
      r.sourceId ??
      get('src', '源表号') ??
      (info?.lines ? r[info.cols.length + 2] : undefined)
    const line = get('line', '行号')
    const entry = r.rowKind === 'entry' || (!r.rowKind && info?.lines)
    const markEntry =
      entry && fields[j] !== 'voucherMark' && info?.cols[j] !== '整张'
    const key = markEntry
      ? (r.markKey ?? r[info!.cols.length] ?? r.rowId)
      : voucher
    const canMark = !!key && entry
    const save = (tag?: string, note?: string) =>
      run(async () => {
        await call('mark', {
          tabId: page === '凭证' ? tabId + '-paper' : tabId,
          epoch,
          kind: markEntry ? '分录' : '凭证',
          key,
          tag,
          note,
        })
        if (page.endsWith('清单') || info?.rows)
          await load({ ...view, rects: [] })
        else refresh((x) => x + 1)
        msg(note === undefined ? '勾选已更新' : '勾选与备注已保存')
      })
    const code = get('code', '科目编码')
    return {
      voucher:
        voucher && page !== '凭证' ? () => openVoucher(voucher, r) : undefined,
      source: id && +id > 0 && +line > 0 ? () => sourceAt(id, line) : undefined,
      mark: canMark ? () => save() : undefined,
      save: canMark && (markEntry || !entry) ? save : undefined,
      tag: r.tag,
      note: r.note,
      newTab:
        voucher || code
          ? () =>
              add({
                ...makeTab(
                  voucher ? '凭证' : '明细',
                  fresh({
                    ...blank,
                    page: voucher ? '凭证' : '明细',
                    voucher: voucher || '',
                    code: voucher ? '' : code,
                    from: voucher ? 0 : q.from,
                    to: voucher ? 0 : q.to,
                  }),
                ),
                origin: tabId,
              })
          : undefined,
    }
  }
  function sourceAt(id: string, line: string) {
    if (+id > 0)
      run(async () =>
        locate(await call<Source>('source', { id: +id, index: +line })),
      )
  }
  function open(row: RecordRow, j: number) {
    if (row.rowKind === 'gap' || row.rowKind === 'subtotal') return
    const r = row.raw ?? row
    const field = shown[j],
      code = r[fields.indexOf(info?.colKeys ? 'code' : '科目编码')]
    const subject = r[fields.indexOf(info?.colKeys ? 'name' : '科目名称')]
    const aux = r[fields.indexOf(info?.colKeys ? 'dims' : '辅助项目')]
    const action = context(row, j)
    if (
      [
        'src',
        'line',
        'file',
        'sheet',
        '源表号',
        '行号',
        '来源文件',
        '工作表',
      ].includes(field)
    ) {
      action.source?.()
      return
    }
    const restrictions = { rawPeriod: q.rawPeriod, adjustments: q.adjustments }
    // 空白和零金额单元格只用于进入下一层，不新增借贷筛选。
    const side = !Number(row[j])
      ? q.side
      : ['dr', '借方发生'].includes(field)
        ? '借'
        : ['cr', '贷方发生'].includes(field)
          ? '贷'
          : q.side
    if (cross) {
      const dim = q.crossDim || '@party'
      navigate(
        '辅助余额',
        {
          ...restrictions,
          balanceMode: '辅助汇总',
          side,
          code,
          exactCode: true,
          aux: q.aux,
          exactAux: q.exactAux,
          auxKeys: q.auxKeys,
          auxPeriodKeys: q.auxPeriodKeys,
          dimFilters: [
            ...new Map<string, string>([[dim, ''], ...(q.dimFilters ?? [])]),
          ],
        },
        subject,
      )
      return
    }
    if (isBalance) {
      const source = row.rowKind === 'aux' ? row : (row.raw ?? row)
      const range = (q.balanceMode ?? '原表') === '原表' && info?.balanceRange
      const period = range && range.from && range.to
        ? { from: range.from, to: range.to, rawPeriod: range.to % 100 > 12 ? range.rawPeriod : undefined }
        : range && range.rawPeriod && /^\d{4}$/.test(range.rawPeriod)
          ? { from: +range.rawPeriod * 100 + 1, to: +range.rawPeriod * 100 + 12, rawPeriod: undefined }
          : restrictions
      if (page === '辅助余额' && range && (source.sourceLines?.length ?? 0) > 1) {
        const zero = (key: string) => /^-?0(\.0+)?$/.test(source[fields.indexOf(key)])
        if ((side !== '贷' ? zero('dr') : true) && (side !== '借' ? zero('cr') : true)) {
          msg('本行所查方向没有发生额。同组合其他行的分录请从有发生额的行查看。')
          return
        }
      }
      const periods = source.auxPeriodKeys ?? []
      const detail = !!periods?.length || !!row.auxiliary || page === '辅助余额'
      const members = periods?.length
        ? [...new Set(periods.map(([, key]) => key))]
        : source.auxKeys
      navigate(
        detail ? '辅助明细' : '明细',
        {
          code,
          unassigned:
            row.rowKind === 'unassigned'
              ? info?.children?.get(code)?.dimBy
              : undefined,
          ...period,
          ...(detail && !members?.length
            ? auxLink(
                row.auxiliary ??
                  (page === '辅助余额' && row.rowId
                    ? JSON.parse(row.rowId)[1]
                    : aux) ??
                  '',
                q.dimFilters,
              )
            : {}),
          ...(detail && members?.length
            ? {
                aux: members[0],
                auxKeys: members,
                auxPeriodKeys: periods,
                dimFilters: q.dimFilters,
                exactAux: true,
              }
            : {}),
          exactCode: detail || row.rowKind === 'unassigned',
          side,
        },
        subject,
      )
    } else if (
      ['account', 'name', 'code', '科目编码', '科目名称'].includes(field)
    ) {
      navigate(
        page === '凭证' ? '明细' : '余额',
        { code, level: 99, ...(page === '凭证' ? { from: 0, to: 0 } : {}) },
        subject,
      )
    } else if (['dims', '辅助项目'].includes(field) && aux)
      navigate('辅助明细', {
        code,
        ...restrictions,
        ...auxLink(row.auxiliary ?? aux, q.dimFilters),
      })
    else if (!['entryMark', 'voucherMark', '分录', '整张'].includes(field))
      action.voucher?.()
  }
  function locateCategory(prefix: string) {
    const i = categoryIndex(info?.rows ?? [], prefix)
    if (i < 0) return err('当前范围内无该类科目')
    go({ ...view, position: { ...view.position, top: i } })
  }
  async function output(
    copy: boolean,
    format?: string,
    headers = false,
    selectionOnly = false,
  ) {
    if (!info || job) return
    cancel.current = false
    err('')
    msg('')
    task(copy ? '准备复制…' : '准备导出…')
    const a = {
      tabId: page === '凭证' ? tabId + '-paper' : tabId,
      jobId: tabId,
      net: !!q.net,
      epoch,
      rects: mapped(),
      mode: selectionOnly ? '选区' : mode,
      format,
    }
    try {
      const selected = a.mode === '选区'
      const local =
        cross ||
        q.unassigned ||
        (selected &&
          info.rows &&
          rects.some(([a, , c]) =>
            info.rows!.slice(a, c + 1).some((r) => r.index == null),
          ))
      if (info.rows && (local || (copy && selected))) {
        const { columns, lines } = localSelection(!selected, !copy)
        if (!lines.length || !columns.length) throw Error('请先选择有效数据')
        const labels = columns.map((j) => names[j])
        if (copy) {
          await writeTable(headers || !selected ? [labels, ...lines] : lines)
          msg('已复制（元）')
        } else
          msg(
            await exportSheet(tabId, {
              title: pages[page] ?? page,
              headers: labels,
              rows: lines,
              colMeta: columns.map((j) => ({
                role: amountKeys.includes(shown[j]) ? 'amount' : 'text',
                key: shown[j],
              })),
            }),
          )
        return
      }
      if (copy) {
        const count = await call<number>('copyStart', a)
        const parts: string[] = []
        for (let i = 0; i < count; i += 4096) {
          if (cancel.current) throw Error('已取消复制')
          task('复制 ' + i.toLocaleString() + ' / ' + count.toLocaleString())
          parts.push(
            await call<string>('copyChunk', {
              tabId: a.tabId,
              index: i,
              epoch,
            }),
          )
        }
        if (cancel.current) throw Error('已取消复制')
        let values = parts.join('').slice(0, -2)
        if (a.mode === '选区' && journal) {
          const selectedFields = shown.filter((_, j) =>
            rects.some(([, b, , d]) => b <= j && j <= d),
          )
          const order = selectedFields.flatMap((k) =>
            k === 'account'
              ? [fields.indexOf('code'), fields.indexOf('name')]
              : [fields.indexOf(k)],
          )
          const sorted = [...order].sort((a, b) => a - b)
          values = values
            .split('\r\n')
            .map((line) => {
              const cells = line.split('\t')
              const get = (k: string) =>
                cells[sorted.indexOf(fields.indexOf(k))]
              return selectedFields
                .map((k) =>
                  k === 'account'
                    ? [get('code'), get('name')].join(' ').trim()
                    : get(k),
                )
                .join('\t')
            })
            .join('\r\n')
          if (headers) values = withHeaders(names, rects, values)
        } else if (headers) values = withHeaders(info.cols, a.rects, values)
        await writeTable(values)
        const warning = /(?:^|[\t\n])-?\d[\d.]{15,}(?=[\t\r]|$)/.test(values)
        msg(
          '已复制原始值（元） ' +
            count.toLocaleString() +
            ' 行' +
            (warning ? '，超精度数字保留文本，请核对 Excel 格式' : ''),
        )
      } else {
        const progress = new Channel<number>()
        progress.onmessage = (n) =>
          task('导出已处理 ' + n.toLocaleString() + ' 行')
        const out = await invoke<{
          path: string
          count: number
          large?: number
        } | null>('save_table', { a, progress }).then(
          (result) => {
            if (!result?.large)
              window.dispatchEvent(
                new CustomEvent('ledger-export-end', {
                  detail: { count: result?.count },
                }),
              )
            return result
          },
          (error) => {
            window.dispatchEvent(
              new CustomEvent('ledger-export-end', {
                detail: { error: String(error) },
              }),
            )
            throw error
          },
        )
        if (out?.large) {
          warn(out.large)
          return
        }
        msg(out ? '已导出 ' + out.count + ' 行至 ' + out.path : '已取消导出')
      }
    } catch (e) {
      err(String(e))
    } finally {
      task('')
    }
  }
  function filter(k: keyof Filter, label: string, type = 'text') {
    return (
      <input
        aria-label={label}
        placeholder={label}
        type={type}
        value={k === 'aux' ? displayDims(q.aux) : String(q[k])}
        onCompositionStart={() => {
          composing.current = true
        }}
        onCompositionEnd={(e) => {
          composing.current = false
          update({ [k]: e.currentTarget.value }, true)
        }}
        onChange={(e) => update({ [k]: e.target.value }, true)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && !e.nativeEvent.isComposing) update({})
        }}
      />
    )
  }
  const selected = Boolean(rects.length)
  const hint =
    (isBalance && book.journalOnly && !book.estimate
      ? '尚无余额表，可在更多筛选中开启期初为0推算。'
      : info?.note || '') +
    (prefs.操作提示 === '开启'
      ? ' 双击钻取，右键查看来源，复制使用原始元。'
      : '')
  const status = (
    <div className="status" title={hint}>
      <b>
        {info?.filteredTotals || info?.lines ? '筛选 ' : ''}
        {info?.count.toLocaleString() ?? 0} 行 · {prefs.金额单位}
      </b>
      {page.includes('明细') && q.runningBalance && (
        <span>期初 {fmt(info?.open)}</span>
      )}
      {job ? (
        <>
          {job}
          <button
            onClick={() => {
              cancel.current = true
              void invoke('stop_job', { jobId: tabId })
            }}
          >
            取消任务
          </button>
        </>
      ) : (
        <>
          {message && <span>{message}</span>}
          {!message && <small>{hint}</small>}
        </>
      )}
    </div>
  )
  const values: Total['values'] = info?.lines
    ? {
        dr: info?.debit,
        cr: info?.credit,
        借方金额: info?.debit,
        贷方金额: info?.credit,
        借方合计: info?.debit,
        贷方合计: info?.credit,
      }
    : {
        dr: info?.filteredTotals?.dr ?? undefined,
        cr: info?.filteredTotals?.cr ?? undefined,
      }
  const totals: Total[] = cross
    ? [{ label: <>{info?.note}</>, values: info?.cross ?? {} }]
    : page === '余额' && info?.fullTotals
      ? balanceTotals(info, q)
      : [{ label: status, values }]
  const extra = [
    q.aux,
    q.number,
    q.include,
    q.exclude,
    q.start,
    q.end,
    q.side,
    q.low,
    q.high,
    q.zero,
    q.idle,
    q.full,
    page === '余额' && q.level !== 1,
  ].filter(Boolean).length
  return (
    <div className="pane" ref={root}>
      {stage ? (
        <>
          {book.estimate &&
            ['资产负债表', '利润表', '财务分析'].includes(stage) && (
              <div className="estimate-notice" title={estimateHelp}>
                已开启按期初为0推算
              </div>
            )}
          <Panel
            templates={templates}
            importPreview={importPreview}
            openOriginal={openOriginal}
            visible={visible}
            revision={
              ['账龄分析', '余额来源', '账龄核实记录'].includes(stage)
                ? book.revision + agingTick
                : book.revision
            }
            tabId={tabId}
            estimate={book.estimate}
            periods={book.periods.flat()}
            yearRanges={book.years}
            bookPath={book.path}
            changeCategory={(name) => updateTab({ initial: name, title: name })}
            initialCode={tab.view.q.code}
            openPage={(n, params) => {
              const next = makeTab(n)
              if (params?.from && params.to) {
                next.range = [params.from, params.to]
                next.view.q.code = params.code ?? ''
                next.origin = tabId
              }
              add(next)
            }}
            initialTab={tab.initial}
            active={active}
            override={override}
            adjust={adjust}
            range={range}
            setRange={setRange}
            key={
              ['账龄分析', '余额来源', '账龄核实记录'].includes(stage)
                ? stage
                : stage + book.estimate
            }
            name={stage}
            start={book.start}
            end={book.end}
            source={sourceAt}
            close={tab.origin ? () => backTo(tab.origin!) : close}
            openSource={openSource}
            closeSource={closeSource}
            openTab={openTab}
            sourcePayload={sourcePayload}
            drill={(params) => {
              navigate(
                params.voucher
                  ? '凭证'
                  : params.aux ||
                      params.auxKeys?.length ||
                      params.dimFilters?.length
                    ? '辅助明细'
                    : '明细',
                params,
              )
            }}
          />
        </>
      ) : (
        <div className="panel">
          <div
            className={
              'tools filters ' +
              (page === '余额' || journal || auxiliary || page === '凭证'
                ? 'core'
                : '')
            }
          >
            <button
              onClick={() => previous()}
              disabled={!stack.length && !tab.origin}
            >
              ‹ 返回
            </button>
            <button
              aria-label="返回路径"
              disabled={!stack.length}
              onClick={() => showPaths(true)}
            >
              ▾
            </button>
            {paths && (
              <div className="dismiss" onClick={() => showPaths(false)}>
                <div
                  className="popup"
                  style={{
                    top: 68,
                    left: root.current?.getBoundingClientRect().left,
                  }}
                >
                  {stack.map((v, i) => (
                    <button key={i} onClick={() => previous(i)}>
                      {caption(v, account)}
                    </button>
                  ))}
                </div>
              </div>
            )}
            {isBalance && book.journalOnly && !book.estimate && (
              <small title={hint}>尚无余额表</small>
            )}
            {isBalance && (
              <搜索下拉框
                aria-label="余额来源"
                value={q.balanceMode ?? '原表'}
                onChange={(e) =>
                  update({
                    balanceMode: e.target.value as Filter['balanceMode'],
                    balanceRangeKey: undefined,
                  })
                }
              >
                <option>原表</option>
                <option>辅助汇总</option>
                {book.estimate && <option>推算</option>}
              </搜索下拉框>
            )}
            {page === '明细' && q.leading != null && (
              <>
                <搜索下拉框
                  aria-label="首位数"
                  value={q.leading}
                  onChange={(e) => update({ leading: +e.target.value })}
                >
                  <option value={0}>全部非零金额</option>
                  {[1, 2, 3, 4, 5, 6, 7, 8, 9].map((d) => (
                    <option value={d} key={d}>首位数 {d}</option>
                  ))}
                </搜索下拉框>
                <button onClick={() => update({ leading: undefined, codes: undefined })}>
                  解除首位数筛选
                </button>
              </>
            )}
            {page.includes('明细') && (
              <label>
                <input
                  type="checkbox"
                  checked={!!q.runningBalance}
                  onChange={(e) => update({ runningBalance: e.target.checked })}
                />
                逐笔滚算
              </label>
            )}
            {auxiliary && (
              <AuxTools
                q={{
                  ...q,
                  balanceMode: q.balanceMode ?? '原表',
                  balanceRangeKey: info?.balanceRange?.key ?? q.balanceRangeKey,
                }}
                update={update}
                accounts={accounts}
                revision={book.revision}
              />
            )}
            {page !== '凭证' && (
              <>
                {q.rawPeriod && (
                  <button
                    title="清除原始期间"
                    onClick={() => update({ rawPeriod: undefined })}
                  >
                    原始期间 {q.rawPeriod} ×
                  </button>
                )}
                {q.adjustments && q.to % 100 === 12 && (
                  <button
                    title="恢复包含全部调整期"
                    onClick={() => update({ adjustments: undefined })}
                  >
                    {q.adjustments.length
                      ? '仅含 ' + q.adjustments.join('、')
                      : '不含调整期'}{' '}
                    ×
                  </button>
                )}
                <PeriodPicker
                  start={book.start}
                  end={book.end}
                  from={q.from}
                  to={q.to}
                  rawPeriod={q.rawPeriod}
                  adjustments={q.adjustments}
                  periods={book.periods.flat()}
                  years={book.years}
                  change={(patch) =>
                    update({ ...patch, balanceRangeKey: undefined })
                  }
                  originalLabel={
                    isBalance ? info?.balanceRange?.label : undefined
                  }
                />
                {isBalance &&
                  info?.balanceRange &&
                  (info.balanceRanges && info.balanceRanges.length > 1 ? (
                    <搜索下拉框
                      aria-label="余额表来源期间"
                      value={info.balanceRange.key}
                      onChange={(e) =>
                        update({ balanceRangeKey: e.target.value })
                      }
                    >
                      {info.balanceRanges.map((r) => (
                        <option key={r.key} value={r.key}>
                          {r.label}
                        </option>
                      ))}
                    </搜索下拉框>
                  ) : null)}
                {page === '辅助明细' && (
                  <搜索下拉框
                    aria-label="辅助明细来源"
                    value={q.auxSource ?? ''}
                    onChange={(e) => update({ auxSource: e.target.value })}
                  >
                    <option value="">合并查看</option>
                    <option>主账</option>
                    <option>辅助账</option>
                  </搜索下拉框>
                )}
                {journal ? (
                  <JournalTools
                    q={q}
                    update={update}
                    accounts={accounts}
                    tree={!!q.tree}
                    toggle={() =>
                      setView({ ...view, q: { ...q, tree: !q.tree } })
                    }
                  />
                ) : page === '余额' ? (
                  <BalanceTools q={q} update={update} locate={locateCategory} />
                ) : (
                  !auxiliary && filter('code', '科目编码')
                )}
                {isBalance && (
                  <button onClick={() => update({ net: !q.net })}>
                    {q.net ? '借正贷负' : '方向 + 余额'}
                  </button>
                )}
                {journal
                  ? filter('include', '摘要关键词')
                  : auxiliary
                    ? null
                    : filter('search', '编码或名称')}
                {journal && (
                  <button onClick={() => showMore(true)}>列设置</button>
                )}
                {!cross && (
                  <button onClick={() => showMore(true)}>
                    更多筛选{extra ? ' (' + extra + ')' : ''}
                  </button>
                )}
                {more && (
                  <Drawer title="更多筛选" close={() => showMore(false)}>
                    <div className="extra">
                      {journal && (
                        <>
                          {filter('search', '科目名称或编码')}
                          {page === '序时账' && (
                            <label>
                              <input
                                type="checkbox"
                                checked={!!q.splitAccount}
                                onChange={(e) =>
                                  update({ splitAccount: e.target.checked })
                                }
                              />
                              拆分会计科目
                            </label>
                          )}
                          {[
                            'qty',
                            'unit',
                            'price',
                            'fx',
                            'rawp',
                            'dim:一级编码',
                            'dim:一级科目',
                            ...new Set(
                              accounts.flatMap((a) =>
                                (a.dims ?? [])
                                  .filter((k) => !k.endsWith('未拆分'))
                                  .map((k) => 'dim:' + k),
                              ),
                            ),
                          ].map((k, i) => (
                            <label key={k}>
                              <input
                                type="checkbox"
                                checked={!!q.optional?.includes(k)}
                                onChange={(e) =>
                                  update({
                                    optional: e.target.checked
                                      ? [...(q.optional ?? []), k]
                                      : q.optional?.filter((x) => x !== k),
                                  })
                                }
                              />
                              {[
                                '数量',
                                '单位',
                                '单价',
                                '原币及汇率',
                                '原始期间',
                              ][i] ?? k.slice(4)}
                            </label>
                          ))}
                        </>
                      )}
                      {page !== '余额' && filter('aux', '辅助项目 · 空格组合')}
                      {(page === '序时账' || page === '明细') && (
                        <搜索下拉框
                          aria-label="空辅助筛选"
                          value={q.unassigned ?? ''}
                          onChange={(e) =>
                            update({
                              unassigned: e.target.value || undefined,
                              aux: '',
                              dimFilters: [],
                              monthly: false,
                            })
                          }
                        >
                          <option value="">不限辅助</option>
                          <option value="原始组合">全部辅助为空</option>
                          {[
                            ...new Set(accounts.flatMap((a) => a.dims ?? [])),
                          ].map((k) => (
                            <option key={k} value={k}>
                              未挂{k}
                            </option>
                          ))}
                        </搜索下拉框>
                      )}
                      {!isBalance && (
                        <>
                          {filter('number', '凭证字号')}
                          {filter('include', '摘要包含')}
                          {filter('exclude', '排除')}

                          <label>
                            起始日 {filter('start', '起始日', 'date')}
                          </label>
                          <label>
                            截止日 {filter('end', '截止日', 'date')}
                          </label>
                          <搜索下拉框
                            value={q.side}
                            onChange={(e) => update({ side: e.target.value })}
                          >
                            <option value="">借贷方向</option>
                            <option>借</option>
                            <option>贷</option>
                          </搜索下拉框>
                          {filter('low', '最低金额')}
                          {filter('high', '最高金额')}
                        </>
                      )}
                      {isBalance && (
                        <>
                          {page === '余额' && (
                            <label>
                              <input
                                type="checkbox"
                                checked={!!q.quantity}
                                onChange={(e) =>
                                  update({ quantity: e.target.checked })
                                }
                              />
                              数量发生列
                            </label>
                          )}
                          {(['zero', 'idle', 'full'] as const).map((k, i) => (
                            <label key={k}>
                              <input
                                type="checkbox"
                                checked={q[k]}
                                onChange={(e) =>
                                  update({ [k]: e.target.checked })
                                }
                              />
                              {
                                [
                                  '仅看期末有余额',
                                  '仅看本期有发生',
                                  '显示全称',
                                ][i]
                              }
                            </label>
                          ))}
                          <label
                            className="estimate-switch"
                            title={estimateHelp}
                          >
                            <input
                              type="checkbox"
                              checked={book.estimate}
                              disabled={!!busy}
                              onChange={(e) => {
                                const estimate = e.target.checked
                                run(async () => {
                                  const next = await call<
                                    Book & { agingWarning?: string }
                                  >('config', { estimate })
                                  setBook(next)
                                  if (next?.agingWarning)
                                    msg(next.agingWarning)
                                  update({
                                    balanceMode: estimate ? '推算' : '原表',
                                    balanceRangeKey: undefined,
                                  })
                                })
                              }}
                            />
                            {estimateLabel}
                          </label>
                        </>
                      )}
                      <button onClick={() => go(fresh({ ...blank, page }))}>
                        重置
                      </button>
                      <搜索下拉框
                        aria-label="缩放"
                        value={zoom}
                        onChange={(e) => scale(+e.target.value)}
                      >
                        {[0.85, 1, 1.15, 1.3, 1.5].map((x) => (
                          <option key={x} value={x}>
                            {Math.round(x * 100)}%
                          </option>
                        ))}
                      </搜索下拉框>

                      <button onClick={() => showMore(false)}>完成</button>
                    </div>
                  </Drawer>
                )}
              </>
            )}
            {page === '凭证' && info?.directory && (
              <VoucherTools
                d={info.directory}
                origin={view.origin}
                nav={info.nav}
                direct={{
                  tabId: tabId + '-nav',
                  epoch: 0,
                  source: info.rows?.[0]?.markKey ?? '',
                  key: q.voucher,
                  scope: 'all',
                  query: { page: '序时账' },
                }}
                active={active}
                error={err}
                jump={(voucher, origin, nav) =>
                  go({ ...fresh({ ...q, voucher }), origin, nav })
                }
              />
            )}
            {q.sort.length > 0 && (
              <button onClick={() => update({ sort: [] })}>恢复原序</button>
            )}
            <div className="spacer" />
            {page !== '凭证' && (
              <搜索下拉框
                className="export-mode"
                value={mode}
                onChange={(e) => scope(e.target.value)}
              >
                {[
                  '选区',
                  '全部筛选结果',
                  ...(q.unassigned
                    ? []
                    : [
                        '整表',
                        ...(info?.lines ? ['所选分录', '完整凭证'] : []),
                      ]),
                ].map((m) => (
                  <option key={m}>{m}</option>
                ))}
              </搜索下拉框>
            )}
            <button
              disabled={!info?.count || !!job}
              onClick={() => void output(true)}
            >
              复制
            </button>
            <button
              className="primary"
              disabled={!info?.count || !!job}
              onClick={() => void output(false)}
            >
              导出 XLSX
            </button>
          </div>{' '}
          {(isBalance || cross) && (message || job) && (
            <div className="band">{job || message}</div>
          )}
          {auxiliary &&
            info &&
            info.count === 0 &&
            !!(q.aux || q.dimFilters?.length) && (
              <div className="band">
                {q.from && Math.floor(q.from / 100) === Math.floor(q.to / 100)
                  ? '该年度无匹配记录'
                  : '当前范围无匹配记录'}
              </div>
            )}
          {page === '辅助余额' && info?.note && (
            <div className="band">{info.note}</div>
          )}
          {page === '辅助明细' && info && (
            <div className="band">
              筛选借方 {fmt(info.debit)}　贷方 {fmt(info.credit)}　{info.note}
            </div>
          )}
          <div className="ledger-work">
            {page === '明细' && q.tree && !focusMode && (
              <AccountTree accounts={accounts} q={q} update={update} />
            )}
            {page === '凭证' &&
              info &&
              visible &&
              (info.directory && info.rows?.length ? (
                <VoucherPaper
                  key={q.voucher}
                  info={info}
                  hit={
                    info.nav?.current ??
                    (view.origin
                      ? { v: q.voucher, source: view.origin.source, count: 1 }
                      : undefined)
                  }
                  org={book.org || book.book || book.path.split(/[\\/]/).pop()!}
                  position={view.position}
                  save={markVoucher}
                  actions={context}
                  error={err}
                  drill={(code, name, aux) =>
                    navigate(
                      aux ? '辅助明细' : '明细',
                      { code, ...auxLink(aux || '') },
                      name,
                    )
                  }
                />
              ) : (
                <p className="none">当前账套没有可查阅的凭证。</p>
              ))}
            {page !== '凭证' && info && visible && (
              <Grid
                key={epoch + '-' + markVersion}
                epoch={info.epoch}
                count={info.rows?.length ?? info.count}
                rects={rects}
                setRects={(r) => {
                  selection.current = r
                  setView((old) => ({ ...old, rects: r }))
                  scope(r.length ? '选区' : '全部筛选结果')
                }}
                sort={
                  q.sortKeys?.map(([k, d]): [number, boolean] => [
                    shown.indexOf(
                      k === 'code' && shown.includes('account') ? 'account' : k,
                    ),
                    d,
                  ]) ?? q.sort
                }
                onSort={(sort) => {
                  if (
                    !cross &&
                    !['entryMark', 'running', 'dir'].includes(
                      shown[sort.at(-1)?.[0] ?? -1],
                    )
                  )
                    update({ sort })
                }}
                error={err}
                zoom={zoom}
                copy={(headers) => {
                  if (selected) void output(true, undefined, headers, true)
                }}
                live={{
                  rows: page === '余额' ? info.rows : undefined,
                  columns: names,
                  colKeys: shown,
                  compact: journal || isBalance || cross,
                  compare,
                  widths: journal
                    ? journalWidths(shown)
                    : page === '余额'
                      ? balanceWidths
                      : cross
                        ? { ...auxWidths, code: 86, name: 190, dims: 130 }
                        : auxiliary
                          ? auxWidths
                          : undefined,
                  render: journal
                    ? (r, k) =>
                        k === 'entryMark' ? (
                          r.rowKind === 'subtotal' ? (
                            ''
                          ) : (
                            <input
                              aria-label="勾选分录"
                              type="checkbox"
                              checked={r[0] === '☑'}
                              onChange={() => context(r, 0).mark?.()}
                            />
                          )
                        ) : undefined
                    : page === '余额'
                      ? (r, k) => accountCell(q, info, r, k, update, account)
                      : undefined,
                  totals,
                  actions: context,
                  title: pages[page] ?? page,
                  position: view.position,
                  load: async (index) =>
                    info.rows?.slice(index, index + 512) ??
                    (await readPage(tabId, epoch, index)).map((r, i) =>
                      journal || page === '辅助余额'
                        ? Object.assign(
                            project(r, fields, shown, index + i, q.net),
                            { auxiliary: r.auxiliary },
                          )
                        : r,
                    ),
                  open,
                  toggle: (row, j) => context(row, j).mark?.(),
                }}
              />
            )}
          </div>
          {selectionEnabled && visible && selected && stat && (
            <SelectionBar stat={stat} pending={stat.rects !== rects} />
          )}
          {!info && <footer>{status}</footer>}
        </div>
      )}
      {large && (
        <div className="veil">
          <div className="pop">
            <h3>共 {large.toLocaleString()} 行，Excel 打开可能较慢</h3>
            {['csv', 'xlsx'].map((f) => (
              <button
                key={f}
                onClick={() => {
                  warn(undefined)
                  void output(false, f)
                }}
              >
                {f === 'csv' ? '轻量 CSV' : '继续 XLSX'}
              </button>
            ))}
            <button onClick={() => warn(undefined)}>取消</button>
          </div>
        </div>
      )}
      {source && (
        <SourceDialog source={source} close={() => locate(undefined)} />
      )}
      {busy && (
        <div className="busy" role="status">
          {busy}
        </div>
      )}
      {error && (
        <div className="error" role="alert">
          {error} <button onClick={() => err('')}>知道了</button>
        </div>
      )}
    </div>
  )
}
