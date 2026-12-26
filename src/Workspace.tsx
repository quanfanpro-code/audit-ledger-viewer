import { Display, type useSettings, amountText } from './偏好'
import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { Channel, invoke } from '@tauri-apps/api/core'
import { Grid, type Position } from './Grid'
import { writeTable, type Rect, type Sort } from './ledger'
import {
  call,
  ImportPanel, review,
  Report,
  Templates,
  type Card,
  type History,
  type Trial,
  type MappingChoice,
} from './Import'
import './workspace.css'
import { Finance } from './Finance'
import { Stage } from './Stage'
import { Brand } from './Brand'
type Book = {
  org: string
  book: string
  path: string
  start: number
  end: number
  periods: string[][]
  estimate: boolean
  journalOnly: boolean
}
const estimateLabel = '无余额表时按期初为0推算'
const estimateHelp = '默认关闭。仅在客户未提供余额表、可从建账时点按零起算时开启。逐年累计序时账，已有真实余额表的科目始终优先用原表。'
type Info = {
  epoch: number
  cols: string[]
  lines: boolean
  debit: number
  credit: number
  open: number | null
  note: string
  count: number
}
type Filter = {
  page: string
  from: number
  to: number
  sort: Sort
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
  direct: boolean
  full: boolean
  voucher: string
}
type View = { q: Filter; rects: Rect[]; position: Position }
type Source = {
  labels: string[]
  row: string[]
  file: string
  sheet: string
  line: number
}
const pages: Record<string, string> = {
  余额: '科目余额表',
  序时账: '序时账',
  明细: '科目明细账',
  辅助余额: '辅助余额表',
  辅助明细: '辅助明细账',
  凭证: '凭证查阅',
  分录清单: '分录清单',
  凭证清单: '凭证清单',
  体检: '账套勾稽体检',
}
const blank: Filter = {
  page: '序时账',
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
  expand: [],
  zero: false,
  idle: false,
  direct: false,
  full: false,
  voucher: '',
}
const fresh = (q: Filter): View => ({
  q,
  rects: [],
  position: { top: 0, left: 0 },
})
const month = (n: number) =>
  n ? String(n).slice(0, 4) + '-' + String(n).slice(4) : ''
const text = (s: string) => s.replace('-', '')
const menu = [
  ['账簿', '余额', '序时账', '明细', '辅助余额', '辅助明细', '凭证'],
  ['已勾选清单', '分录清单', '凭证清单'],
  ['复核', '体检'],
]
const help = {
  导入前强制预览:
    '第一次导账会自动弹出识别确认卡，不必点这里。同格式的表再导入时，软件会记住列规则，没发现异常就直接导入。想每次都先看一眼确认卡，就从这里选文件。',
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
  const preview = dir && stem && dir.replace(/\\$/, '') + '\\' + stem + '.auditbook'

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
        <p>这一步只用来选定空白账套文件（.auditbook）存在哪里、叫什么名字；建好后再导入客户的科目余额表和序时账。</p>
        {error && <span role="alert" className="warn">{error}</span>}
        <label htmlFor="book-dir">1. 账套存储目录{error && !dir && ' · 这里需要选择'}</label>
        <div>
          <input aria-invalid={!!error && !dir} id="book-dir" readOnly value={dir} title={dir} placeholder="请选择文件夹" />
          <button type="button" disabled={busy} onClick={() => run(pickDir)}>
            选择文件夹
          </button>
        </div>
        <label htmlFor="book-name">2. 账套名称{error && dir && ' · 这里需要填写'}</label>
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
        <small>{preview ? '将保存到 ' + preview : '自动补上 .auditbook 后缀'}</small>
        <div>
          <button type="button" disabled={busy} onClick={cancel}>取消</button>
          <button className="primary" disabled={busy}>确定新建</button>
        </div>
      </form>
    </dialog>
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
  const [guide, setGuide] = useState(false)
  const { prefs, dialog, show, themeButton } = display
  const fmt = (x?: number | null) => (x == null ? '—' : amountText(x, prefs))
  const [override, adjust] = useState<boolean>()
  const [range, setRange] = useState<[number, number]>()
  const [stage, setStage] = useState(''),
    [resume, setResume] = useState('')
  const Panel = stage === '财务分析' ? Finance : Stage
  const [book, setBook] = useState<Book>(),
    [info, setInfo] = useState<Info>(),
    [view, setView] = useState<View>(fresh(blank))
  const { q, rects } = view,
    page = q.page,
    epoch = info?.epoch
  const [stack, back] = useState<View[]>([]),
    tabs = useRef<Record<string, View>>({})
  const [rules, setRules] = useState<string[][]>([])
  const [busy, setBusy] = useState(''),
    [error, err] = useState(''),
    [message, msg] = useState(''),
    [zoom, scale] = useState(1)
  const [cards, showCards] = useState<Card[]>(),
    [importError, setImportError] = useState<string>(),
    [trial, setTrial] = useState<Trial>(),
    [report, result] = useState<Trial>(),
    [history, templates] = useState<History>()
  const [stat, stats] = useState<Record<string, number>>(),
    [find, number] = useState(''),
    [choices, choose] = useState<string[][]>(),
    [source, locate] = useState<Source>()
  const [settings, configure] = useState(false),
    [mode, scope] = useState('全部筛选结果'),
    [job, task] = useState(''),
    [large, warn] = useState<number>(),
    [markVersion, refresh] = useState(0)
  const composing = useRef(false),
    ticket = useRef(0),
    cancel = useRef(false),
    timer = useRef(0),
    selection = useRef<Rect[]>([])
  const isBalance = page === '余额' || page === '辅助余额'
  function run(fn: () => Promise<void>, title = '正在处理…') {
    err('')
    setBusy(title)
    void fn()
      .catch((e) => err(String(e)))
      .finally(() => setBusy(''))
  }
  async function load(next: View) {
    clearTimeout(timer.current)
    const n = ++ticket.current
    setView(next)
    selection.current = next.rects
    stats(undefined)
    setInfo(undefined)
    msg('')
    const data = await call<Info>('query', { q: next.q })
    if (n !== ticket.current) return
    setInfo(data)
    scope(next.rects.length ? '选区' : '全部筛选结果')
  }
  function go(next: View) {
    run(() => load(next), '正在查询…')
  }
  function update(patch: Partial<Filter>, delay = false) {
    const next = fresh({ ...q, ...patch })
    setView(next)
    clearTimeout(timer.current)
    if (composing.current) return
    if (delay) timer.current = window.setTimeout(() => go(next), 400)
    else go(next)
  }
  function navigate(name: string, params?: Partial<Filter>) {
    setStage('')
    if (!params) setResume('')
    const origin = { ...view, rects: selection.current }
    tabs.current[page] = origin
    if (params) back([...stack, origin])
    else back([])
    const prior = tabs.current[name]
    go(
      !params && prior && prior.q.from === q.from && prior.q.to === q.to
        ? prior
        : fresh({ ...blank, from: q.from, to: q.to, page: name, ...params }),
    )
  }
  function previous() {
    const last = stack.at(-1)
    if (last) {
      back(stack.slice(0, -1))
      go(last)
    }
  }
  async function manage(op: string, args?: object) {
    const b = await call<Book | null>(op, args)
    if (!b && op !== 'close') return
    clearTimeout(timer.current)
    ticket.current++
    tabs.current = {}
    setStage('')
    setResume('')
    adjust(undefined)
    setRange(undefined)
    setBook(b ?? undefined)
    setInfo(undefined)
    back([])
    msg('')
    number('')
    stats(undefined)
    setView(fresh(blank))
    selection.current = []
    if (b) await load(fresh(blank))
    if (op === 'new') {
      setCreating(false)
      collapse(false)
    }
  }
  useEffect(() => {
    run(() => manage('startup'))
  }, [])
  useEffect(() => {
    stats(undefined)
    if (!epoch || !rects.length) return
    let active = true
    const id = setTimeout(
      () =>
        void call<Record<string, number>>('stats', { epoch, rects })
          .then((x) => {
            if (active) stats(x)
          })
          .catch((e) => {
            if (active) err(String(e))
          }),
      130,
    )
    return () => {
      active = false
      clearTimeout(id)
    }
  }, [rects, epoch])
  async function finish(
    key: string,
    auto?: boolean,
    rules?: Record<string, string>,
    mapping?: MappingChoice[],
    defer?: boolean,
  ) {
    const t = await call<Trial>('commit', { key, auto, rules, mapping, defer })
    showCards(undefined)
    setTrial(undefined)
    templates(undefined)
    setInfo(undefined)
    await manage('info')
    result(t)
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
  async function voucher(id = 0) {
    const rows = await call<string[][]>('candidates', {
      key: q.voucher,
      no: find,
      id,
    })
    if (!rows.length) {
      msg('未找到对应凭证')
      return
    }
    if (rows.length === 1) openVoucher(rows[0][0])
    else choose(rows)
  }
  function openVoucher(key: string) {
    choose(undefined)
    if (page === '凭证') update({ voucher: key })
    else navigate('凭证', { voucher: key })
  }
  function toggle(r: string[], j: number) {
    const line = info?.cols[j] === '分录'
    const key =
      page === '凭证清单' ? r[8] : r[(info?.cols.length ?? 23) + (line ? 0 : 1)]
    run(async () => {
      await call('mark', { kind: line ? '分录' : '凭证', key, epoch })
      if (page.endsWith('清单')) await load({ ...view, rects: [] })
      else refresh((x) => x + 1)
      msg('勾选已保存')
    })
  }
  function sourceAt(id: string, line: string) {
    if (+id > 0)
      run(async () =>
        locate(await call<Source>('source', { id: +id, index: +line })),
      )
  }
  function open(r: string[], j: number) {
    const col = info?.cols[j] ?? ''
    if (page === '体检') {
      if (j === 4 && r[4]) openVoucher(r[4])
      else if (j === 3 && r[3]) navigate('明细', { code: r[3] })
      else sourceAt(r[5], r[6])
      return
    }
    if (isBalance) {
      if (j >= 14) {
        sourceAt(r[14], r[15])
        return
      }
      if (j === 2 && page === '余额') {
        expand(r[0])
        return
      }
      const aux = page === '辅助余额' || j === 3
      navigate(aux ? '辅助明细' : '明细', {
        code: r[0],
        aux: r[3].replaceAll('；', ' '),
        side: j === 6 ? '借' : j === 7 ? '贷' : '',
      })
      return
    }
    if (page === '凭证清单') {
      openVoucher(r[8])
      return
    }
    if (j === 2 || j === 3) {
      navigate(page === '凭证' ? '明细' : '余额', {
        code: r[2],
        level: 99,
        ...(page === '凭证' ? { from: 0, to: 0 } : {}),
      })
      return
    }
    if (j === 5 && r[5]) {
      navigate('辅助明细', { code: r[2] })
      return
    }
    if (j >= 17 && j <= 19) {
      sourceAt(r.at(-1)!, r[19])
      return
    }
    if (!['分录', '整张'].includes(col)) openVoucher(r.at(-2)!)
  }
  function expand(code: string) {
    update({
      expand: q.expand.includes(code)
        ? q.expand.filter((v) => v !== code)
        : [...q.expand, code],
    })
  }
  async function output(copy: boolean, format?: string) {
    if (!info || job) return
    cancel.current = false
    err('')
    msg('')
    task(copy ? '准备复制…' : '准备导出…')
    const a = { epoch, rects, mode, format }
    try {
      if (copy) {
        const count = await call<number>('copyStart', a)
        const parts: string[] = []
        for (let i = 0; i < count; i += 4096) {
          if (cancel.current) throw Error('已取消复制')
          task('复制 ' + i.toLocaleString() + ' / ' + count.toLocaleString())
          parts.push(await call<string>('copyChunk', { index: i, epoch }))
        }
        if (cancel.current) throw Error('已取消复制')
        const values = parts.join('').slice(0, -2)
        await writeTable(values)
        const warning = /(?:^|[\t\n])-?\d[\d.]{15,}(?=[\t\r]|$)/.test(values)
        msg(
          '已复制 ' +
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
        } | null>('save_table', { a, progress })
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
        value={String(q[k])}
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
  const button = (label: string, op: string) => (
    <button onClick={() => run(() => manage(op))}>{label}</button>
  )
  const selected = Boolean(rects.length)
  return (
    <Display.Provider value={prefs}>
      <div
        className="shell real"
        data-theme={prefs.主题}
        style={{ fontFamily: prefs.字体, fontSize: +prefs.字号 }}
      >
        {dialog}
        <aside className={small ? 'small' : ''}>
          <Brand small={small} toggle={() => collapse(!small)} />
          <nav hidden={small}>
            {book && (
              <>
                <section>
                  <button className="import" onClick={() => setGuide(true)}>
                    导入账簿
                  </button>
                  <HelpButton
                    label="导入前强制预览"
                    onClick={() => run(() => pick(true))}
                  />
                  <HelpButton
                    label="导入结构映射"
                    onClick={() => run(getTemplates)}
                  />
                </section>
                <section>
                  <div className="group">报表与分析</div>
                  {[
                    '财务分析',
                    '财务报表',
                    '往来重分类',
                    '月间分析',
                    '对方科目分析',
                  ].map((n) => (
                    <button
                      className={stage === n ? 'current' : ''}
                      disabled={!book.periods.length}
                      key={n}
                      onClick={() => {
                        setResume('')
                        setStage(n)
                      }}
                    >
                      {n}
                    </button>
                  ))}
                </section>
                {menu.map(([title, ...items]) => (
                  <section key={title}>
                    <div className="group">{title}</div>
                    {items.map((name) => (
                      <button
                        key={name}
                        disabled={!book.periods.length}
                        className={book.periods.length && !stage && page === name ? 'current' : ''}
                        onClick={() => navigate(name)}
                      >
                        {pages[name]}
                      </button>
                    ))}
                  </section>
                ))}
              </>
            )}
            <section>
              <div className="group">设置</div>
              <button onClick={() => show(true)}>显示偏好</button>
              {book && (
                <HelpButton
                  label="单位与辅助维度"
                  onClick={() =>
                    run(async () => {
                      const h = await call<History>('history')
                      setRules(h.rules)
                      configure(true)
                    })
                  }
                />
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
            </section>
          </nav>
          <div className="version" hidden={small}>离线查阅 · {prefs.金额单位}</div>
        </aside>
        <main>
          <header>
            {book ? (
              <>
                <strong title={book.path}>
                  {book.org || book.path.split('\\').at(-1)}　{book.book}
                </strong>
                <div className="spacer" />
                <button onClick={() => setCreating(true)}>新建</button>
                {button('切换账套', 'open')}
                <button
                  onClick={() =>
                    run(async () => {
                      const p = await call<string>('pack')
                      if (p) msg('已另存至 ' + p)
                    })
                  }
                >
                  另存完整账套
                </button>
                {button('关闭', 'close')}
              </>
            ) : (
              <>
                <strong>工作台</strong>
                <div className="spacer" />
                <span className="badge">本机存储</span>
              </>
            )}
            {themeButton}
          </header>
          {book?.estimate &&
            !!book.periods.length &&
            (stage
              ? stage !== '对方科目分析'
              : isBalance || ['明细', '辅助明细', '体检'].includes(page)) && (
              <div className="estimate-notice" role="note">
                <strong>已开启按期初为0推算</strong>
                有余额表的科目优先用原表，其余按序时账跨年滚算。请结合建账时点核实期初。
              </div>
            )}
          {!book ? (
            <div className="welcome">
              <div className="eyebrow">单体账套　/　离线复核</div>
              <h1>打开账套，开始查账</h1>
              <p>
                第一步：点击“新建账套”，先选定空账套的存储目录并起名。
                <br />
                第二步：建好账套后，点“导入账簿”，选择客户的科目余额表和序时账。辅助账可稍后补导。
                <br />
                已有 .auditbook 账套文件可直接点击“打开账套”，接续上次的勾选记录。
              </p>
              <button className="primary" onClick={() => setCreating(true)}>
                新建账套
              </button>
              {button('打开账套', 'open')}
            </div>
          ) : !book.periods.length ? (
            <div className="welcome empty-book">
              <h1>当前账套还是空的</h1>
              <p>
                下一步请导入客户的科目余额表和序时账。辅助账可以一起导入，也可以稍后补导。
              </p>
              <button className="primary" onClick={() => setGuide(true)}>
                导入账簿
              </button>
              {message && <p role="status">{message}</p>}
            </div>
          ) : stage ? (
            <Panel
              override={override}
              adjust={adjust}
              range={range}
              setRange={setRange}
              key={stage + book.estimate}
              name={stage}
              start={book.start}
              end={book.end}
              source={sourceAt}
              close={() => setStage('')}
              drill={(params) => {
                setResume(stage)
                navigate(
                  params.voucher ? '凭证' : params.aux ? '辅助明细' : '明细',
                  params,
                )
              }}
            />
          ) : (
            <>
              <div className="tabs">
                {resume && (
                  <button onClick={() => setStage(resume)}>返回{resume}</button>
                )}
                <button disabled={!stack.length} onClick={previous}>
                  返回
                </button>
                <button className="active">{pages[page]}</button>
                {Object.keys(tabs.current)
                  .filter((x) => x !== page)
                  .slice(-4)
                  .map((x) => (
                    <button key={x} onClick={() => navigate(x)}>
                      {pages[x]}
                    </button>
                  ))}
                <div className="spacer" />
                <select
                  aria-label="缩放"
                  value={zoom}
                  onChange={(e) => scale(+e.target.value)}
                >
                  {[0.85, 1, 1.15, 1.3, 1.5].map((x) => (
                    <option key={x} value={x}>
                      {Math.round(x * 100)}%
                    </option>
                  ))}
                </select>
              </div>
              <div className="panel">
                <div className="tools filters">
                  {page !== '凭证' && (
                    <>
                      <input
                        aria-label="起始月份"
                        type="month"
                        value={month(q.from || book.start)}
                        onChange={(e) =>
                          update({ from: +text(e.target.value) }, true)
                        }
                      />{' '}
                      至
                      <input
                        aria-label="截止月份"
                        type="month"
                        value={month(q.to || book.end)}
                        onChange={(e) =>
                          update({ to: +text(e.target.value) }, true)
                        }
                      />
                      {page !== '体检' && filter('code', '科目编码')}
                      {filter(
                        'search',
                        page === '体检' ? '搜索检查结果' : '编码或名称',
                      )}
                      {page !== '体检' &&
                        page !== '余额' &&
                        filter('aux', '辅助项目 · 空格组合')}
                      {!isBalance && (
                        <>
                          {page !== '体检' && filter('number', '凭证字号')}
                          {filter(
                            'include',
                            page === '体检' ? '差异包含' : '摘要包含',
                          )}
                          {filter('exclude', '排除')}
                          {page !== '体检' && (
                            <>
                              <label>起始日 {filter('start', '起始日', 'date')}</label>
                              <label>截止日 {filter('end', '截止日', 'date')}</label>
                              <select
                                value={q.side}
                                onChange={(e) =>
                                  update({ side: e.target.value })
                                }
                              >
                                <option value="">借贷方向</option>
                                <option>借</option>
                                <option>贷</option>
                              </select>
                              {filter('low', '最低金额')}
                              {filter('high', '最高金额')}
                            </>
                          )}
                        </>
                      )}
                      {isBalance && (
                        <>
                          {page === '余额' && (
                            <>
                              <button
                                onClick={() => update({ level: 1, expand: [] })}
                              >
                                回到一级
                              </button>
                              <select
                                value={q.level}
                                onChange={(e) =>
                                  update({ level: +e.target.value, expand: [] })
                                }
                              >
                                {[1, 2, 3, 4, 5, 6, 7, 8, 9, 99].map((x) => (
                                  <option key={x} value={x}>
                                    {x === 99
                                      ? '全部级次'
                                      : '展开至 ' + x + ' 级'}
                                  </option>
                                ))}
                              </select>
                              <button
                                disabled={!selected}
                                onClick={() =>
                                  run(async () => {
                                    const [r] = await call<string[][]>('page', {
                                      epoch,
                                      index: rects[0][0],
                                    })
                                    expand(r[0])
                                  })
                                }
                              >
                                展开 / 收起
                              </button>
                              <button
                                disabled={!selected}
                                onClick={() =>
                                  run(async () => {
                                    const [r] = await call<string[][]>('page', {
                                      epoch,
                                      index: rects[0][0],
                                    })
                                    navigate('辅助余额', { code: r[0] })
                                  })
                                }
                              >
                                联查辅助账
                              </button>
                            </>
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
                              {['隐藏零余额', '隐藏无发生', '显示全称'][i]}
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
                                  setBook(
                                    await call<Book>('config', { estimate }),
                                  )
                                  await load(fresh(q))
                                })
                              }}
                            />
                            {estimateLabel}
                          </label>
                        </>
                      )}
                      {page === '凭证清单' && (
                        <label>
                          <input
                            type="checkbox"
                            checked={q.direct}
                            onChange={(e) =>
                              update({ direct: e.target.checked })
                            }
                          />
                          仅直接勾选
                        </label>
                      )}
                      <button onClick={() => update({ ...blank, page })}>
                        重置
                      </button>
                    </>
                  )}
                  {page === '凭证' && (
                    <>
                      <button onClick={() => run(() => voucher(-1))}>
                        上一张
                      </button>
                      <button onClick={() => run(() => voucher(1))}>
                        下一张
                      </button>
                      <input
                        value={find}
                        placeholder="凭证号或凭证字号"
                        onChange={(e) => number(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' && !e.nativeEvent.isComposing)
                            run(() => voucher())
                        }}
                      />
                      <button onClick={() => run(() => voucher())}>
                        按号直达
                      </button>
                      {q.voucher && (
                        <>
                          <b>{JSON.parse(q.voucher).join('　')}</b>
                          <button
                            onClick={() =>
                              run(async () => {
                                await call('mark', {
                                  kind: '凭证',
                                  key: q.voucher,
                                  epoch,
                                })
                                refresh((x) => x + 1)
                              })
                            }
                          >
                            勾选 / 取消整张凭证
                          </button>
                        </>
                      )}
                    </>
                  )}
                </div>
                <div className="tools actions">
                  <button onClick={() => update({ sort: [] })}>恢复原序</button>
                  {info?.lines && (
                    <button
                      title="勾选当前选区第一行。也可点击右侧分录列"
                      disabled={!selected}
                      onClick={() =>
                        run(async () => {
                          const [row] = await call<string[][]>('page', {
                            epoch,
                            index: rects[0][0],
                          })
                          toggle(row, 20)
                        })
                      }
                    >
                      勾选分录
                    </button>
                  )}
                  {page === '凭证清单' && (
                    <button
                      disabled={!selected}
                      onClick={() =>
                        run(async () => {
                          const [row] = await call<string[][]>('page', {
                            epoch,
                            index: rects[0][0],
                          })
                          toggle(row, 21)
                        })
                      }
                    >
                      切换整张勾选
                    </button>
                  )}
                  <select value={mode} onChange={(e) => scope(e.target.value)}>
                    {[
                      '选区',
                      '全部筛选结果',
                      '整表',
                      ...(info?.lines ? ['所选分录', '完整凭证'] : []),
                    ].map((m) => (
                      <option key={m}>{m}</option>
                    ))}
                  </select>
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
                  <div className="spacer" />
                  <b>{info?.count.toLocaleString() ?? 0} 行</b>
                  {page.includes('明细') && <span>期初 {fmt(info?.open)}</span>}
                  {(info?.lines || page === '凭证清单') && (
                    <>
                      <span>筛选借方 {fmt(info?.debit)}</span>
                      <span>贷方 {fmt(info?.credit)}</span>
                    </>
                  )}
                </div>
                {info && (
                  <Grid
                    key={epoch + '-' + markVersion}
                    epoch={info.epoch}
                    count={info.count}
                    rects={rects}
                    setRects={(r) => {
                      selection.current = r
                      setView((old) => ({ ...old, rects: r }))
                      scope(r.length ? '选区' : '全部筛选结果')
                    }}
                    sort={q.sort}
                    onSort={(sort) => update({ sort })}
                    error={err}
                    zoom={zoom}
                    copy={() => {
                      if (selected) void output(true)
                    }}
                    live={{
                      columns: info.cols,
                      title: pages[page],
                      position: view.position,
                      load: (index) => call('page', { epoch, index }),
                      open,
                      toggle,
                    }}
                  />
                )}
                <footer>
                  <div>
                    {job ? (
                      <>
                        <b>{job}</b>
                        <button
                          onClick={() => {
                            cancel.current = true
                            void invoke('stop_job')
                          }}
                        >
                          取消任务
                        </button>
                      </>
                    ) : (
                      <small>
                        {isBalance && book.journalOnly && !book.estimate
                          ? '已导入序时账，尚无科目余额表。如需估算，可勾选“无余额表时按期初为0推算”。'
                          : info?.note}　
                        {message ||
                          (prefs.操作提示 === '关闭'
                            ? ''
                            : page === '体检'
                              ? '双击科目编码查明细，双击凭证标识看整张凭证，有来源行号时可双击查看原表。'
                              : isBalance
                                ? '双击级次展开，双击金额查对应方向明细'
                                : '双击凭证字号查看整张凭证，双击科目反查，Shift 追加排序')}
                      </small>
                    )}
                  </div>
                  <div>
                    {['sum', 'avg', 'count', 'numbers', 'max', 'min'].map(
                      (k, i) => (
                        <span key={k}>
                          {
                            [
                              '求和',
                              '平均',
                              '计数',
                              '数值计数',
                              '最大',
                              '最小',
                            ][i]
                          }
                          　
                          {k === 'count' || k === 'numbers'
                            ? (stat?.[k] ?? '—')
                            : fmt(stat?.[k])}
                        </span>
                      ),
                    )}
                  </div>
                </footer>
              </div>
            </>
          )}
        </main>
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
                run(() => pick(), '读取账表并核对…')
              }}
            >
              <strong id="guide-title">导入账簿</strong>
              <p>
                请选择<b>同一家公司、同一本账</b>的表格。隐藏的工作表会自动忽略。
              </p>
              <p>
                按住 Ctrl 可同时选中<b>科目余额表</b>和<b>序时账</b>。
                如果客户还给了辅助余额表或辅助明细账，也可以一起选。没给就先导前两张，以后随时可以补导。
              </p>
              <small>
                余额表缺期间时，一起选上同年序时账，软件会核对发生额并自动填写能确定的月份。支持 Excel（.xlsx / .xlsm / .xlsb / .xls）和 .csv 文件。
              </small>
              <div>
                <button type="button" onClick={() => setGuide(false)}>
                  取消
                </button>
                <button className="primary" autoFocus>选择账簿文件</button>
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
        {report && (
          <div className="veil">
            <div className="dialog" role="dialog" aria-label="导入完成">
              <div className="tools">
                <strong>导入完成</strong>
                <div className="spacer" />
                <button
                  className="primary"
                  autoFocus
                  onClick={() => {
                    result(undefined)
                    navigate('体检')
                  }}
                >
                  查看勾稽体检
                </button>
                <button aria-label="开始查账" onClick={() => result(undefined)}>
                  直接开始查账
                </button>
              </div>
              <div className="scroll">
                <p>{report.failed ? '数据已保存。建议先查看勾稽体检，核对差异和缺项。' : '数据已保存。可直接查账，也可先查看勾稽体检。'}</p>
                <Report t={report} />
              </div>
            </div>
          </div>
        )}
        {choices && (
          <div className="veil">
            <div className="pop">
              <h3>请选择原始期间及凭证</h3>
              {choices.map((r) => (
                <button
                  className="batch"
                  key={r[0]}
                  onClick={() => openVoucher(r[0])}
                >
                  原始期间 {r[1]}　{r.slice(2).join('　')}
                </button>
              ))}
              <button onClick={() => choose(undefined)}>取消</button>
            </div>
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
          <div className="veil">
            <div className="pop">
              <button onClick={() => locate(undefined)}>返回</button>
              <h3>
                {source.file} / {source.sheet}　第 {source.line} 行
              </h3>
              {source.labels.map((x, i) => (
                <p key={i}>
                  {x}　{source.row?.[i]}
                </p>
              ))}
            </div>
          </div>
        )}
        {settings && (
          <div className="veil">
            <form
              className="pop account-settings"
              onInvalid={e=>{
                const field=e.target as HTMLInputElement
                field.setCustomValidity('这里需要填写'+field.name)
              }}
              onInput={e=>(e.target as HTMLInputElement).setCustomValidity('')}
              onSubmit={(e) => {
                e.preventDefault()
                const form = new FormData(e.currentTarget)
                const data = {
                  ...Object.fromEntries(form),
                  estimate: form.has('estimate'),
                }
                run(async () => {
                  setBook(await call<Book>('config', data))
                  configure(false)
                  await load(view)
                })
              }}
            >
              <h3>账套归属与辅助主维度</h3>
              <p className="pair">
                <label>单位（必填）<input
                  required
                  name="单位"
                  placeholder="单位"
                  defaultValue={book?.org}
                /></label>
                <label>账簿（必填）<input
                  required
                  name="账簿"
                  placeholder="账簿"
                  defaultValue={book?.book}
                /></label>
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
              <p>按明细科目指定主维度，留空恢复自动选择</p>
              {rules
                .filter((r) => r[1])
                .map((r) => (
                  <small className="batch" key={r[0]}>
                    {r.join('　')}
                  </small>
                ))}
              <p className="pair">
                <label>明细科目<input name="key" placeholder="科目编码" /></label>
                <label>主维度<input name="rule" placeholder="如 客户、项目、贷款行" /></label>
              </p>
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
    </Display.Provider>
  )
}
