import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { UIEvent } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { useDisplay, amountText } from '../偏好'
import { Drawer } from '../components/Drawer'
import { 搜索下拉框 } from '../components/搜索下拉框'
import type { Props } from '../Stage'
import { analysisChoices } from '../Finance'
import {
  aging,
  agingCalculate,
  agingExport,
  agingImport,
  agingReview,
  agingSettings,
  agingTemplate,
  bandLabels,
  dec4,
  defaultLimits,
  fmtDec4,
  sumDec,
  type AgingOpeningRow,
  type AgingOpening,
  type AgingOpeningControl,
  type AgingImportPreview,
  type AgingPending,
  type AgingPendingRow,
  type AgingRecord,
  type AgingReconcile,
  type AgingReviews,
  type AgingRow,
  type AgingSourceQuery,
  type AgingSources,
  type AgingSourceRow,
  type AgingStatus,
} from '../aging'
import './账龄分析.css'

type Sheets = '按科目汇总' | '按单位明细' | '原账核对'
type MainStatus = Omit<AgingStatus, 'state'> & {
  state: AgingStatus['state'] | 'invalid' | 'error'
}
type Decision = '承接原款' | '按新款计龄' | '排除' | '退回待核实'
const reviewNote =
  '账龄结果依据当前已保存的人工判断。没有把握时可以暂不处理，保留待核实状态。'

// 纳入账龄的归集科目名称（与后端分类表一致）；保留原编码与名称展示，未知编码原样显示。
const agingSubjectNames: Record<string, string> = {
  '1121': '应收票据',
  '1122': '应收账款',
  '1123': '预付账款',
  '1221': '其他应收款',
  '1486': '合同资产',
  '2202': '应付账款',
  '2203': '预收账款',
  '2204': '合同负债',
  '2241': '其他应付款',
}
// 后端八类标准归集科目（classify.rs CATEGORIES）；非标一级科目需单独确认纳入类别。
const standardSubjects: [string, string][] = [
  ['1122', '应收账款'],
  ['1123', '预付账款'],
  ['1221', '其他应收款'],
  ['1486', '合同资产'],
  ['2202', '应付账款'],
  ['2203', '预收账款'],
  ['2241', '其他应付款'],
  ['2204', '合同负债'],
]
const categoryNames = standardSubjects.map(([, name]) => name)
const subjectLabel = (code: string) =>
  agingSubjectNames[code] ? code + '　' + agingSubjectNames[code] : code

function useRun() {
  const [busy, wait] = useState(false)
  const [error, err] = useState('')
  async function run(fn: () => Promise<void>, cancelText?: string) {
    err('')
    wait(true)
    try {
      await fn()
    } catch (e) {
      const text = String(e)
      err(cancelText && text.includes('取消') ? cancelText : text)
    } finally {
      wait(false)
    }
  }
  return { busy, error, err, run }
}

// 一行 = 一个可展开的父对象；同一对象借贷分方向时后端返回两行，这里只归组展示，不轧差。
// 合计一律用万分之一元整数（BigInt 十进制）累加，不使用 JS 浮点。
type Parent = {
  key: string
  rowKey: string
  dir?: '借' | '贷'
  name: string
  lines: AgingRow[]
  closing: bigint
  opening: bigint
  bands: bigint[]
}

// 与后端 classify::NO_AUX_PREFIX / BLANK_DETAIL 一致：仅按约定前缀识别无辅助分支，前端不猜名字。
const NO_AUX_PREFIX = '无辅助 · '
const BLANK_DETAIL = '（未填明细）'
function isNoAuxBranch(key: string) {
  return key.startsWith(NO_AUX_PREFIX)
}
function parentCounts(parents: { key: string }[]) {
  const real = new Set<string>()
  const branch = new Set<string>()
  const blank = new Set<string>()
  for (const p of parents) {
    if (isNoAuxBranch(p.key)) branch.add(p.key)
    else if (p.key === BLANK_DETAIL) blank.add(p.key)
    else real.add(p.key)
  }
  return { real: real.size, branch: branch.size, blank: blank.size }
}
// 子行必须与父行同方向，且逐项、逐档合计等于父行，防止借贷混入或错档。
function verifyChildren(parent: Parent, rows: AgingRow[]) {
  if (!rows.length) throw new Error(`展开 ${parent.name} 未返回子行，请刷新后重试`)
  let closing = 0n
  let opening = 0n
  const bands: bigint[] = []
  for (const r of rows) {
    if (parent.dir && r.dir !== parent.dir)
      throw new Error(`展开 ${parent.name} 的子行方向与父行不一致，拒绝混入另一方向`)
    closing += dec4(r.closing)
    opening += dec4(r.opening)
    ;(r.bands ?? []).forEach((v, i) => {
      while (bands.length <= i) bands.push(0n)
      bands[i] += dec4(v)
    })
  }
  if (closing !== parent.closing || opening !== parent.opening)
    throw new Error(`展开 ${parent.name} 的子行合计与父行不一致，请刷新后重试`)
  const n = Math.max(parent.bands.length, bands.length)
  for (let i = 0; i < n; i += 1) {
    if ((parent.bands[i] ?? 0n) !== (bands[i] ?? 0n))
      throw new Error(`展开 ${parent.name} 的子行第 ${i + 1} 档合计与父行不一致，请刷新后重试`)
  }
}

function unitSummary({ real, branch, blank }: ReturnType<typeof parentCounts>) {
  return [real + ' 户', branch && '无辅助分支 ' + branch + ' 项', blank && '未填明细 ' + blank + ' 项']
    .filter(Boolean).join(' · ')
}

function groupRows(rows: AgingRow[]): Parent[] {
  // 同一对象兼有借贷时后端返回两行（rowId=对象|方向），这里按“对象+方向”各自成行，绝不轧差或合并成一行。
  const map = new Map<string, Parent>()
  for (const r of rows) {
    const rowKey = r.key + '\u0001' + (r.dir ?? '')
    let p = map.get(rowKey)
    if (!p) {
      p = {
        key: r.key,
        rowKey,
        dir: r.dir,
        name: r.name,
        lines: [],
        closing: 0n,
        opening: 0n,
        bands: [],
      }
      map.set(rowKey, p)
    }
    const need = Math.max(p.bands.length, r.bands?.length ?? 0)
    while (p.bands.length < need) p.bands.push(0n)
    p.lines.push(r)
    p.closing += dec4(r.closing)
    p.opening += dec4(r.opening)
    ;(r.bands ?? []).forEach((v, i) => (p!.bands[i] += dec4(v)))
  }
  return [...map.values()]
}

export function Aging({
  visible,
  revision,
  tabId,
  drill,
  openSource,
  closeSource,
  openTab,
}: Props) {
  const prefs = useDisplay()
  const m = (v: string | number) => amountText(v, prefs)
  const { busy, error, err, run } = useRun()
  const [calculating, setCalc] = useState(false)
  const [message, msg] = useState('')
  const [status, setStatus] = useState<MainStatus>()
  // 回到页签或重导后，先核实当前结果编号再发起各表查询。
  const [checkedRevision, checked] = useState<number>()
  const canRead = visible && checkedRevision === revision
  const [sheet, view] = useState<Sheets>('按单位明细')
  const [code, setCode] = useState('')
  const [search, find] = useState('')
  const [rows, setRows] = useState<AgingRow[]>([])
  // rows 实际对应的视图键（结果上下文+页面+科目+搜索）；旧行还在但筛选已变时不发起联查。
  const [rowsView, rowsFor] = useState('')
  // 单科目“一年以上”由后端 olderThanDays=365 聚合返回：sure 为按批次达标金额，spanned 为期初区间跨界金额。
  const [older, setOlder] = useState<{ key: string; sure: string; spanned: string } | null>(null)
  const [kids, kidsFor] = useState<Record<string, AgingRow[]>>({})
  const [open, opened] = useState<string[]>([])
  const [sort, order] = useState<[number, number] | null>(null)
  const [picked, pick] = useState<[string, number] | null>(null)
  const [reconcile, setReconcile] = useState<AgingReconcile>()
  const [reviews, setReviews] = useState<AgingReviews>()
  const [rules, showRules] = useState(false)
  const [opening, showOpening] = useState(false)
  const [review, showReview] = useState(false)
  const wasReady = useRef(false)
  const lastCtx = useRef('')
  // 状态读取按请求序号核对：较晚发起的读取可覆盖较早结果，较早的迟到响应不得回写。
  const statusSeq = useRef(0)
  // 主表当前选中的截止日（结果段）。页签重新可见时据此按日读取 status，避免无参回到默认段。
  const selectedCutoff = useRef('')
  // 页签被隐藏再返回时浏览器可能把表格滚动位置归零；记住滚动位置并在重新可见时恢复，
  // 与筛选、展开、选中一起构成“返回原位置”的上下文。
  const gridRef = useRef<HTMLDivElement | null>(null)
  const gridScroll = useRef({ left: 0, top: 0 })
  const visibleBefore = useRef(visible)
  useLayoutEffect(() => {
    const back = visible && !visibleBefore.current
    visibleBefore.current = visible
    if (!back) return
    const el = gridRef.current
    if (!el) return
    el.scrollLeft = gridScroll.current.left
    el.scrollTop = gridScroll.current.top
  }, [visible])
  const attachGrid = (el: HTMLDivElement | null) => {
    gridRef.current = el
  }
  const rememberScroll = (e: UIEvent<HTMLDivElement>) => {
    // 页签隐藏（display:none）时浏览器会把滚动位置归零并派发 scroll，不能拿它覆盖记忆。
    if (e.currentTarget.offsetParent === null) return
    gridScroll.current = { left: e.currentTarget.scrollLeft, top: e.currentTarget.scrollTop }
  }

  function apply(s: AgingStatus) {
    checked(revision)
    setStatus(s)
    const ready = s.state === 'ready'
    const nextCtx =
      ready && s.resultId && s.cutoffDate ? s.resultId + '|' + s.cutoffDate : ''
    selectedCutoff.current = ready && s.cutoffDate ? s.cutoffDate : ''
    if (!ready) {
      setRows([])
      rowsFor('')
      opened([])
      kidsFor({})
      setReconcile(undefined)
      // 结果被清空：关闭本页的余额来源页签，旧回调不得重新填数。
      if (wasReady.current) {
        closeSource?.()
        msg('账龄结果已清空，请重新计算')
      }
      lastCtx.current = ''
    } else {
      if (nextCtx !== lastCtx.current) msg('')
      // 结果被新一次计算替换（编号或截止日变化）：同样关闭旧来源页签，不沿用旧来源数据。
      if (wasReady.current && lastCtx.current && nextCtx && lastCtx.current !== nextCtx) {
        closeSource?.()
      }
      lastCtx.current = nextCtx
    }
    wasReady.current = ready
    return s
  }
  // 拒读时清掉旧行和来源，只有后端成功返回未计算时才展示未计算。
  function rejectStatus(reason: unknown) {
    statusSeq.current += 1
    selectedCutoff.current = ''
    const was = wasReady.current
    wasReady.current = false
    lastCtx.current = ''
    setRows([])
    rowsFor('')
    opened([])
    kidsFor({})
    setReconcile(undefined)
    setStatus((old) => ({
      state: /过期|失效|停用|损坏|残缺|清理残留|结果块.*缺失|依据不符|导入历史不符/.test(String(reason))
        ? 'invalid' : 'error',
      startDate: old?.startDate,
      cutoffDate: old?.cutoffDate,
      defaultStart: old?.defaultStart,
      defaultCutoff: old?.defaultCutoff,
      limitsDays: old?.limitsDays ?? defaultLimits,
      includeBills: old?.includeBills ?? false,
      subjectScope: old?.subjectScope,
      subjects: old?.subjects,
    }))
    if (was) closeSource?.()
    msg('')
  }
  function fetchStatus(cutoffDate?: string, fallback = false): Promise<AgingStatus> {
    const seq = ++statusSeq.current
    const request = cutoffDate ? aging.status(cutoffDate) : aging.status()
    return request.then(
      (s) => {
        if (seq === statusSeq.current) return apply(s)
        return s
      },
      (e) => {
        if (seq === statusSeq.current) {
          // 外部替换成不再包含旧截止日的新结果时，回退读取当前默认段，不滞留不可用旧期。
          if (fallback && cutoffDate) return fetchStatus()
          rejectStatus(e)
        }
        throw e
      },
    )
  }
  const refresh = () => fetchStatus()
  useEffect(() => {
    if (!visible) {
      checked(undefined)
      return
    }
    let live = true
    fetchStatus(selectedCutoff.current || undefined, true).catch((e) => {
      if (live) err(String(e))
    })
    return () => {
      live = false
      statusSeq.current += 1
    }
  }, [visible, revision])

  const ctx =
    status?.state === 'ready' && status.resultId && status.cutoffDate
      ? { resultId: status.resultId, cutoffDate: status.cutoffDate }
      : undefined
  const ctxKey = ctx ? ctx.resultId + '|' + ctx.cutoffDate : ''
  const ctxRef = useRef(ctxKey)
  ctxRef.current = ctxKey
  // 子行请求同时核对结果上下文、视图、科目范围与搜索词：切视图/改筛选后旧子行不得写入。
  const viewKey = ctxKey + '\u0001' + sheet + '\u0001' + code + '\u0001' + search
  const viewRef = useRef(viewKey)
  viewRef.current = viewKey
  const olderKey = ctxKey + '\u0001' + sheet + '\u0001' + code + '\u0001' + search
  const olderKeyRef = useRef(olderKey)
  olderKeyRef.current = olderKey
  // 结果编号、截止日、查看视图或科目范围变化后，旧的子行、展开与选中立即失效，
  // 迟到的旧请求（按 ctxKey 核对）也不得重新填回。
  useEffect(() => {
    setRows([])
    rowsFor('')
    kidsFor({})
    opened([])
    pick(null)
    setReconcile(undefined)
  }, [ctxKey, sheet, code])
  // 主表行：只读取当前视图的分户汇总，前端不重算分档、不接收完整序时账。
  useEffect(() => {
    if (!canRead || !ctx || sheet === '原账核对') return
    let live = true
    const asked = ctxKey
    const askedView = viewKey
    const task =
      sheet === '按单位明细'
        ? aging.parties(ctx, { code: code || undefined, search: search || undefined })
        : aging.subjects(ctx)
    task
      .then((x) => {
        if (live && ctxRef.current === asked && viewRef.current === askedView) {
          setRows(x.rows)
          rowsFor(askedView)
        }
      })
      .catch((e) => {
        if (live && ctxRef.current === asked && viewRef.current === askedView) {
          setRows([])
          rowsFor(askedView)
          err(String(e))
        }
      })
    return () => {
      live = false
    }
  }, [canRead, ctxKey, sheet, code, search])
  // 单科目按单位的“一年以上”：由后端 olderThanDays=365 按批次判定并聚合，365 不算、366 算，
  // 期初区间跨界单列 spanned；不取全量明细、不按档位下标前端重算，筛选变化/迟到响应丢弃旧结果。
  useEffect(() => {
    if (!canRead || !ctx || sheet !== '按单位明细' || !code) {
      setOlder(null)
      return
    }
    let live = true
    const asked = olderKey
    setOlder(null)
    aging
      .parties(ctx, { code, search: search || undefined, olderThanDays: 365 })
      .then((x) => {
        if (!live || olderKeyRef.current !== asked) return
        setOlder({
          key: asked,
          sure: sumDec(x.rows.map((r) => r.closing)),
          spanned: sumDec(x.rows.map((r) => r.spanned ?? '0')),
        })
      })
      .catch((e) => {
        if (live && olderKeyRef.current === asked) {
          setOlder(null)
          err(String(e))
        }
      })
    return () => {
      live = false
    }
  }, [canRead, ctxKey, sheet, code, search])
  useEffect(() => {
    if (!canRead || !ctx || sheet !== '原账核对') return
    let live = true
    const asked = ctxKey
    aging
      .reconcile(ctx)
      .then((x) => live && ctxRef.current === asked && setReconcile(x))
      .catch((e) => live && ctxRef.current === asked && err(String(e)))
    return () => {
      live = false
    }
  }, [canRead, ctxKey, sheet])
  useEffect(() => {
    if (!visible) return
    let live = true
    aging
      .reviews()
      .then((x) => live && setReviews(x))
      .catch((e) => live && err(String(e)))
    return () => {
      live = false
    }
  }, [visible, status?.state, status?.resultId, revision])

  const labels = bandLabels(status?.limitsDays ?? defaultLimits)
  const parents = useMemo(() => {
    const list = groupRows(rows)
    if (!sort) {
      // 默认按期末余额降序；同一真实对象（单位或科目 key）的借贷分行相邻，组内借方在前、贷方在后。
      const score = new Map<string, bigint>()
      const firstSeen = new Map<string, number>()
      list.forEach((p, i) => {
        if (!firstSeen.has(p.key)) firstSeen.set(p.key, i)
        const v = p.closing
        const old = score.get(p.key)
        if (old === undefined || v > old) score.set(p.key, v)
      })
      const dirRank = (p: Parent) => (p.dir === '贷' ? 1 : 0)
      return [...list].sort((a, b) => {
        if (a.key !== b.key) {
          const sa = score.get(a.key)!
          const sb = score.get(b.key)!
          if (sa !== sb) return sa > sb ? -1 : 1
          return (firstSeen.get(a.key) ?? 0) - (firstSeen.get(b.key) ?? 0)
        }
        return dirRank(a) - dirRank(b)
      })
    }
    const [k, dir] = sort
    // k：-2 名称、-1 期末余额、-3 其中期初带入；0..n-1 对应各档。
    const val = (p: Parent): string | bigint =>
      k === -2 ? p.name : k === -1 ? p.closing : k === -3 ? p.opening : (p.bands[k] ?? 0n)
    return [...list].sort((a, b) => {
      const x = val(a)
      const y = val(b)
      const cmp =
        typeof x === 'string' && typeof y === 'string'
          ? x.localeCompare(y, 'zh-CN')
          : x < y
            ? -1
            : x > y
              ? 1
              : 0
      return dir * cmp
    })
  }, [rows, sort])
  const dr = sumDec(rows.filter((r) => r.dir !== '贷').map((r) => r.closing))
  const cr = sumDec(rows.filter((r) => r.dir === '贷').map((r) => r.closing))
  const counts = parentCounts(parents)
  const filtered = !!(search || code)
  const olderAmount = (key: 'sure' | 'spanned') => older?.key === olderKey
    ? amountText(older[key], { ...prefs, 零值: '数字' })
    : '…'
  const carrying = fmtDec4(parents.reduce((n, p) => n + p.opening, 0n))

  async function toggle(rowKey: string) {
    if (open.includes(rowKey)) return opened(open.filter((k) => k !== rowKey))
    if (!ctx) return err('账龄结果尚未就绪，请刷新后重试')
    if (rowsView !== viewKey) return msg('筛选结果正在更新，请稍候再展开')
    const parent = parents.find((p) => p.rowKey === rowKey)
    if (!parent) return
    const asked = viewRef.current
    if (!kids[rowKey]) {
      try {
        const child =
          sheet === '按单位明细'
            ? await aging.unitSubjects(ctx, parent.key, code || undefined, parent.dir)
            : await aging.subjectUnits(ctx, parent.key, parent.dir)
        // 结果编号、截止日、视图、科目范围或搜索已变化时，迟到的子行直接丢弃。
        if (viewRef.current !== asked || ctxRef.current !== asked.split('\u0001')[0]) return
        verifyChildren(parent, child.rows)
        kidsFor((old) => ({ ...old, [rowKey]: child.rows }))
      } catch (e) {
        if (viewRef.current === asked && ctxRef.current === asked.split('\u0001')[0])
          err(String(e))
        return
      }
    }
    if (viewRef.current !== asked || ctxRef.current !== asked.split('\u0001')[0]) return
    opened((old) => (old.includes(rowKey) ? old : [...old, rowKey]))
  }
  function sortBy(k: number) {
    order((old) =>
      old && old[0] === k ? [k, -old[1]] : [k, k === -2 ? 1 : -1],
    )
  }
  function openRow(p: Parent, band: number, child?: AgingRow, line?: AgingRow) {
    // 双击行为：单位看整行，期末余额查全部未清批次，档位只查该档，期初带入只看留存款。
    // 借贷分行时按被操作的那一行方向查来源，不把另一方向混入；对象行本身仍保持整行。
    if (!ctx) return msg('账龄结果尚未就绪，请刷新后重试')
    if (rowsView !== viewKey) return msg('筛选结果正在更新，请稍候再查看余额来源')
    const dir = line?.dir ?? child?.dir ?? p.dir
    const base = { resultId: ctx.resultId, cutoffDate: ctx.cutoffDate }
    if (sheet === '按单位明细') {
      // 按单位明细选了单科目时，父行是该科目筛选后的汇总，联查必须带同一科目条件。
      const filterCode = code || child?.key
      const filterName = filterCode
        ? child && filterCode === child.key
          ? child.name
          : agingSubjectNames[filterCode] ?? filterCode
        : undefined
      openSource?.({
        ...base,
        party: p.key,
        partyName: p.name,
        ...(filterCode ? { code: filterCode, codeName: filterName } : {}),
        ...(dir ? { direction: dir } : {}),
        band,
      })
    } else
      openSource?.(
        child
          ? {
              ...base,
              party: child.key,
              partyName: child.name,
              code: p.key,
              codeName: p.name,
              ...(dir ? { direction: dir } : {}),
              band,
            }
          : {
              ...base,
              code: p.key,
              codeName: p.name,
              ...(dir ? { direction: dir } : {}),
              band,
            },
      )
  }
  // 账龄任务使用独立编号（与普通导出页签编号区分），取消只作用于本任务。
  const calcJob = `aging:calc:${tabId}`
  const exportJob = `aging:export:${tabId}`
  async function calculate() {
    if (calculating) {
      await invoke('stop_job', { jobId: calcJob })
      return
    }
    if (busy) return
    if (!useSaved && (!start || !cutoff)) return msg('请选择起算日和截止日')
    if (start > cutoff) return msg('起算日不能晚于截止日')
    setCalc(true)
    await run(async () => {
      try {
        // 首次读取失败时没有可用日期和规则，由后端解析已保存设置及账套默认值。
        await agingCalculate(useSaved ? { jobId: calcJob } : {
          jobId: calcJob,
          startDate: start,
          cutoffDate: cutoff,
          limitsDays: status?.limitsDays ?? defaultLimits,
          includeBills: status?.includeBills ?? false,
        })
        await refresh()
      } finally {
        setCalc(false)
      }
    }, '已取消计算，未产生结果')
  }
  async function commitDate(kind: 'start' | 'cutoff', value: string) {
    // 日期在确认为完整有效值后才生效，半截输入不清空结果。
    if (!value || busy) return
    const nextStart = kind === 'start' ? value : start
    const nextCutoff = kind === 'cutoff' ? value : cutoff
    if (!nextStart || !nextCutoff) return
    if (nextStart > nextCutoff) return msg('起算日不能晚于截止日')
    if (value === (kind === 'start' ? status?.startDate : status?.cutoffDate)) return
    await run(async () => {
      // 仅提交明确手选的那个日期；另一个日期保持原状态（未手选的默认日期不固化）。
      const r = await agingSettings({
        save: true,
        ...(kind === 'start' ? { startDate: nextStart } : { cutoffDate: nextCutoff }),
        ...(status?.limitsDays ? { limitsDays: status.limitsDays } : {}),
        ...(status?.includeBills != null ? { includeBills: status.includeBills } : {}),
      })
      await refresh()
      msg(
        r?.cleared === false
          ? '计算日期已保存，未改动当前结果'
          : '已更改计算日期，账龄结果已清空，请重新计算',
      )
    })
  }
  async function pickCutoff(d: string) {
    if (busy || d === status?.cutoffDate) return
    await run(async () => {
      await fetchStatus(d)
      msg('已切换到截止日 ' + d + ' 的结果段')
    })
  }
  async function exportX() {
    if (!ready || busy) return
    await run(async () => {
      const r = await agingExport({
        jobId: exportJob,
        cutoffDate: status?.cutoffDate ?? cutoff,
        resultId: status?.resultId,
      })
      msg(r ? '已导出 ' + r.path : '已取消导出')
    })
  }
  const pending = reviews?.pendingCount ?? 0
  const ready = status?.state === 'ready'
  const statusFailed = status?.state === 'invalid' || status?.state === 'error'
  const calcLabel = ready || statusFailed ? '重新计算' : '计算账龄'
  const start = status?.startDate ?? status?.defaultStart ?? ''
  const cutoff = status?.cutoffDate ?? status?.defaultCutoff ?? ''
  const useSaved = statusFailed && !start && !cutoff
  const cutoffList = status?.cutoffDates ?? []
  const pendingCount = status?.pendingCount ?? pending
  const openingSource = status?.openingSource || '未记录'
  const scopeText = status?.subjectScope?.length
    ? status.subjectScope.map((x) => x.level + (x.category ? ' ' + x.category : '')).join('、')
    : '全部科目'
  const exportDates = cutoffList.length ? cutoffList : cutoff ? [cutoff] : []
  const exportEnd = exportDates[exportDates.length - 1] || cutoff
  const exportPreviewText = !status?.preview
    ? status?.trial ? '试算' : '正式结果'
    : pendingCount > 0
      ? `核查预览（待核实 ${pendingCount} 项，影响金额 ${m(status.pendingAmount ?? '0')}，仅作预览稿）`
      : '核查预览（存在核对阻断项，仅作预览稿，非正式结果）'

  return (
    <section className="stage finance age">
      <div className="line">
        <button onClick={() => openTab?.('余额')}>返回查账</button>
        <strong>财务分析</strong>
        <搜索下拉框
          aria-label="分析类别"
          value="账龄分析"
          onChange={(e) => {
            if (e.target.value !== '账龄分析') openTab?.(e.target.value)
          }}
        >
          {analysisChoices.map((c) => (
            <option key={c} value={c}>
              {c}
            </option>
          ))}
        </搜索下拉框>
        <label>
          起算日{' '}
          <input
            aria-label="起算日"
            type="date"
            value={start}
            disabled={busy}
            onChange={(e) => commitDate('start', e.target.value)}
          />
        </label>
        <label>
          截止日{' '}
          <input
            aria-label="截止日"
            type="date"
            value={cutoff}
            disabled={busy}
            onChange={(e) => commitDate('cutoff', e.target.value)}
          />
        </label>
        {cutoffList.length > 1 && (
          <label>
            结果段{' '}
            <搜索下拉框
              aria-label="结果截止日"
              value={cutoff}
              disabled={busy}
              onChange={(e) => pickCutoff(e.target.value)}
            >
              {cutoffList.map((d) => (
                <option key={d} value={d}>
                  {d}
                </option>
              ))}
            </搜索下拉框>
          </label>
        )}
        <button
          className="primary"
          disabled={busy && !calculating}
          onClick={() => calculate()}
        >
          {calculating ? '取消计算' : calcLabel}
        </button>
        <button disabled={busy} onClick={() => showRules(true)}>
          计算规则
        </button>
        <button disabled={busy} onClick={() => showOpening(true)}>
          期初账龄设置
        </button>
        <div className="spacer" />
        <button
          disabled={!ready || status?.trial || busy}
          onClick={() => exportX()}
        >
          导出 XLSX
        </button>
      </div>
      {status === undefined ? (
        <div className="empty">正在读取账龄状态…</div>
      ) : !ready ? (
        <div className="empty">
          {busy ? (
            <>
              <progress aria-label="计算进度" />
              <p>正在计算账龄，可切到其他页签继续看账。</p>
            </>
          ) : (
            <>
              <strong>
                {status.state === 'not_calculated' ? '尚未计算账龄'
                  : status.state === 'invalid' ? '旧账龄结果已失效，请重新计算' : '账龄状态读取失败'}
              </strong>
              {useSaved
                ? <p>重新计算将沿用已保存的日期和规则，未设置时使用账套默认值。</p>
                : <p>按 {start} 日初余额起算，截止 {cutoff}，包含当日分录。</p>}
              <button className="primary" onClick={() => calculate()}>
                {calcLabel}
              </button>
            </>
          )}
        </div>
      ) : (
        <>
          <div className="line aging-export-scope" role="note" aria-label="导出范围">
            <span
              style={{
                flex: '1 1 100%',
                minWidth: 0,
                whiteSpace: 'normal',
                lineHeight: 1.5,
                fontSize: 12,
                color: 'var(--muted)',
              }}
            >
              {status.trial ? '试算结果（未保存）' : '导出范围：整份已保存结果（不随当前筛选或搜索缩小，与筛选无关）'}｜起止日：{start} 至 {exportEnd}｜
              {exportDates.length > 1
                ? `截止日列表（共 ${exportDates.length} 期）：${exportDates.join('、')}，每期一张结果页`
                : `截止日：${exportEnd}`}
              ｜期初依据：{openingSource}｜科目范围：{scopeText}｜含票据：
              {status.includeBills ? '是（含应收票据）' : '否（不含应收票据）'}｜预览状态：
              {exportPreviewText}
            </span>
          </div>
          <div className="line secondary">
            {(['按科目汇总', '按单位明细', '原账核对'] as Sheets[]).map((k) => (
              <button
                key={k}
                aria-pressed={sheet === k}
                className={sheet === k ? 'active' : ''}
                onClick={() => {
                  view(k)
                  opened([])
                  pick(null)
                  order(null)
                }}
              >
                {k}
              </button>
            ))}
            {sheet === '按单位明细' && (
              <>
                <搜索下拉框
                  aria-label="科目范围"
                  value={code}
                  onChange={(e) => {
                    setCode(e.target.value)
                    pick(null)
                  }}
                >
                  <option value="">所有科目</option>
                  {(status.subjects ?? []).map((c) => (
                    <option key={c} value={c} label={subjectLabel(c)}>
                      {c}
                    </option>
                  ))}
                </搜索下拉框>
                <input
                  aria-label="搜索往来单位"
                  type="search"
                  placeholder="搜索往来单位"
                  value={search}
                  onChange={(e) => find(e.target.value)}
                />
              </>
            )}
            <div className="spacer" />
            <button
              className={pendingCount ? 'warn' : 'link'}
              onClick={() => {
                if (pendingCount) showReview(true)
                else if (status.preview) {
                  view('原账核对')
                  opened([])
                  pick(null)
                  order(null)
                } else openTab?.('账龄核实记录')
              }}
            >
              {pendingCount
                ? '待核实 ' + pendingCount
                : status.preview
                  ? '核查预览 · 查看核对差异'
                  : '核对通过'}
            </button>
            <span className="dim">金额单位　{prefs.金额单位}</span>
          </div>
          <div className="band">
            {sheet === '原账核对' ? (
              <strong>原账核对　{reconcile?.blockers && '阻断 ' + reconcile.blockers.length + ' 项'}</strong>
            ) : (
              <>
                <strong>{sheet === '按科目汇总' ? '按科目' : code || '所有科目'}</strong>
                {sheet === '按单位明细' ? unitSummary(counts) : counts.real + ' 个科目'}
                {sheet === '按单位明细' && filtered ? '　筛选合计' : '　期末余额'}　借方{' '}
                <b className="money num">{m(dr)}</b>　贷方 <b className="num">{m(cr)}</b>
              </>
            )}
            {sheet === '按单位明细' && !!code && (
              <>
                　一年以上 <b className="num">{olderAmount('sure')}</b>
                　期初区间跨阈值 <b className="num">{olderAmount('spanned')}</b>
                　其中期初带入 <b className="num">{m(carrying)}</b>
              </>
            )}
            <div className="spacer" />
            {status.preview && pendingCount > 0 && (
              <span className="warntext">
                核查预览 · 待核实影响金额 {m(status.pendingAmount ?? '0')}
              </span>
            )}
            {status.preview && pendingCount === 0 && (
              <span className="warntext">
                核查预览 · 存在核对阻断项（仅预览稿，非正式结果）
              </span>
            )}
            {!status.trial && status.completedAt && (
              <span className="soft">已保存 · 完成于 {status.completedAt}</span>
            )}
            <span className="soft">{sheet === '原账核对'
              ? '双击汇总行查看该科目的分户明细'
              : '双击金额查看来源，期初带入的实际账龄可能更长'}</span>
          </div>
          {sheet === '原账核对' ? (
            <Checks
              data={reconcile}
              prefs={prefs}
              jump={(c) => {
                view('按单位明细')
                setCode(c)
                pick(null)
              }}
            />
          ) : (
            <Table
              sheet={sheet}
              parents={parents}
              kids={kids}
              open={open}
              labels={labels}
              sort={sort}
              picked={picked}
              onSort={sortBy}
              onPick={pick}
              onToggle={toggle}
              onSource={openRow}
              m={m}
              gridRef={attachGrid}
              onGridScroll={rememberScroll}
            />
          )}
        </>
      )}
      {message && (
        <div className="feedback" role="status">
          {message}
          <button onClick={() => msg('')}>知道了</button>
        </div>
      )}
      {error && (
        <div className="fault" role="alert">
          {error}
          <button onClick={() => err('')}>知道了</button>
        </div>
      )}
      {rules && status && (
        <RulesDrawer
          status={status}
          close={() => showRules(false)}
          onSaved={async () => {
            showRules(false)
            await refresh()
            msg('已保存计算规则，账龄结果已清空，请重新计算')
          }}
        />
      )}
      {opening && status && (
        <OpeningDialog
          labels={labels}
          status={status}
          close={() => showOpening(false)}
          onSaved={async () => {
            showOpening(false)
            await refresh()
            msg('已保存期初账龄设置，账龄结果已清空，请重新计算')
          }}
        />
      )}
      {review && (
        <ReviewDrawer
          items={reviews?.pending ?? []}
          title="核对转户"
          hint="保存后更新人工记录并清空计算结果，请手动重算。取消不改变原判断。"
          cutoffDate={status?.cutoffDate ?? cutoff}
          close={() => showReview(false)}
          onSaved={async () => {
            const next = await aging.reviews()
            setReviews(next)
            await refresh()
            if (!next.pending.length) showReview(false)
            msg(
              next.pending.length
                ? '已保存核实判断，账龄结果已清空；同批剩余 ' +
                    next.pending.length +
                    ' 项可继续处理，完成后请手动重算'
                : '已保存核实判断，账龄结果已清空，请重新计算',
            )
          }}
        />
      )}
    </section>
  )
}

function Table({
  sheet,
  parents,
  kids,
  open,
  labels,
  sort,
  picked,
  onSort,
  onPick,
  onToggle,
  onSource,
  m,
  gridRef,
  onGridScroll,
}: {
  sheet: '按科目汇总' | '按单位明细'
  parents: Parent[]
  kids: Record<string, AgingRow[]>
  open: string[]
  labels: string[]
  sort: [number, number] | null
  picked: [string, number] | null
  onSort: (k: number) => void
  onPick: (p: [string, number] | null) => void
  onToggle: (key: string) => void
  onSource: (p: Parent, band: number, child?: AgingRow, line?: AgingRow) => void
  m: (v: string | number) => string
  gridRef?: (el: HTMLDivElement | null) => void
  onGridScroll?: (e: UIEvent<HTMLDivElement>) => void
}) {
  // 列：期末余额(-1)、各档(0..n-1)、其中期初带入(-3)；与分档数量无关，空上限时只有一档。
  const keys = [-1, ...labels.map((_, i) => i), -3]
  const counts = parentCounts(parents)
  // 合计与各档按借贷方向分开汇总，口径与上方汇总条一致，不把借贷轧差成一行，也不受展开子行影响。
  const totals = (k: number) => {
    let debit = 0n
    let credit = 0n
    for (const p of parents) {
      const v = k === -1 ? p.closing : k === -3 ? p.opening : (p.bands[k] ?? 0n)
      if (p.dir === '贷') credit += v
      else debit += v
    }
    return { debit, credit }
  }
  const th = (name: string, k: number) => (
    <th
      key={k}
      className={k === -2 ? '' : 'num'}
      role="button"
      onClick={() => onSort(k)}
      title={k === -3 ? '期初带入是余额的其中数，不重复加总' : '点击排序'}
    >
      {name}
      {sort?.[0] === k ? (sort[1] < 0 ? ' ↓' : ' ↑') : ''}
    </th>
  )
  const cells = (p: Parent, child?: AgingRow) =>
    keys.map((k) => {
      const band = k === -1 ? -1 : k === -3 ? -2 : k
      const val = (l: AgingRow) =>
        k === -1 ? l.closing : k === -3 ? l.opening : (l.bands[k] ?? '0')
      const lines = child ? [child] : p.lines
      const shown = lines.filter((l) => dec4(val(l)) !== 0n)
      const key = child ? p.rowKey + '-' + child.key + child.dir : p.rowKey
      return (
        <td
          key={k}
          className={'num ' + (shown.length ? 'live' : 'quiet')}
          aria-selected={picked != null && picked[0] === key && picked[1] === k}
          tabIndex={shown.length === 1 ? 0 : -1}
          title={shown.length ? '双击查看余额来源' : undefined}
          onClick={() => shown.length && onPick([key, k])}
          onDoubleClick={shown.length === 1 ? () => onSource(p, band, child, shown[0]) : undefined}
          onKeyDown={(e) => {
            if (shown.length === 1 && e.key === 'Enter') onSource(p, band, child, shown[0])
          }}
        >
          {shown.length > 1 ? (
            <span className="sides">
              {shown.map((l) => (
                <span
                  key={l.dir}
                  role="button"
                  tabIndex={0}
                  className="side-line"
                  title="双击查看该方向余额来源"
                  onClick={(e) => {
                    e.stopPropagation()
                    onPick([key, k])
                  }}
                  onDoubleClick={(e) => {
                    e.stopPropagation()
                    e.preventDefault()
                    onSource(p, band, child, l)
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') {
                      e.preventDefault()
                      e.stopPropagation()
                      onSource(p, band, child, l)
                    }
                  }}
                >
                  {l.dir} {m(val(l))}
                </span>
              ))}
            </span>
          ) : (
            m(shown.length ? val(shown[0]) : '0')
          )}
        </td>
      )
    })
  return (
    <div className="sheet gridtop" ref={gridRef} onScroll={onGridScroll}>
      <table>
        <thead>
          <tr>
            {th(sheet === '按单位明细' ? '往来单位' : '往来科目', -2)}
            {th('期末余额', -1)}
            {labels.map((h, i) => th(h, i))}
            {th('其中期初带入', -3)}
            <th>备注</th>
          </tr>
        </thead>
        <tbody>
          {parents.map((p) => (
            <Fragment key={p.rowKey}>
              <tr>
                <td>
                  <button
                    className="fold"
                    aria-label={'展开 ' + p.name + (p.dir ? ' ' + p.dir : '')}
                    aria-expanded={open.includes(p.rowKey)}
                    onClick={() => onToggle(p.rowKey)}
                  >
                    {open.includes(p.rowKey) ? '−' : '＋'}
                  </button>
                  <button
                    className="link name"
                    title="双击或按 Enter 查看余额来源"
                    onDoubleClick={() => onSource(p, -1)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        e.preventDefault()
                        onSource(p, -1)
                      }
                    }}
                  >
                    {p.name}
                    {p.dir ? <small className="dim">（{p.dir}）</small> : null}
                  </button>
                  {sheet === '按科目汇总' && open.includes(p.rowKey) && kids[p.rowKey] && (
                    <small className="dim">　{unitSummary(parentCounts(kids[p.rowKey]))}</small>
                  )}
                </td>
                {cells(p)}
                <td className="note">
                  {p.opening !== 0n ? (
                    <button className="link" onClick={() => onSource(p, -2)}>
                      期初带入
                    </button>
                  ) : p.lines.length > 1 ? (
                    '借贷分行'
                  ) : (
                    ''
                  )}
                </td>
              </tr>
              {open.includes(p.rowKey) &&
                (kids[p.rowKey] ?? []).map((c) => (
                  <tr key={p.rowKey + '-' + c.key + c.dir} className="child">
                    <td>
                      <span className="indent" />
                      <button
                        className="link name"
                        title="双击或按 Enter 查看余额来源"
                        onDoubleClick={() => onSource(p, -1, c)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') {
                            e.preventDefault()
                            onSource(p, -1, c)
                          }
                        }}
                      >
                        {sheet === '按单位明细'
                          ? c.key + '　' + c.name
                          : c.name + (c.dir ? '　' + c.dir : '')}
                      </button>
                    </td>
                    {cells(p, c)}
                    <td className="note">{dec4(c.opening) !== 0n ? '期初带入' : ''}</td>
                  </tr>
                ))}
            </Fragment>
          ))}
        </tbody>
        {!!parents.length && (
          <tfoot>
            <tr>
              <td>
                合计 · {counts.real} {sheet === '按单位明细' ? '户' : '个科目'}
                {sheet === '按单位明细' && counts.branch > 0
                  ? ` · 无辅助分支 ${counts.branch} 项`
                  : ''}
                {sheet === '按单位明细' && counts.blank > 0
                  ? ` · 未填明细 ${counts.blank} 项`
                  : ''}
              </td>
              {keys.map((k) => {
                const tv = totals(k)
                const hasDebit = tv.debit !== 0n
                const hasCredit = tv.credit !== 0n
                return (
                  <td key={k} className="num totalcell">
                    {hasDebit && hasCredit ? (
                      <span className="sides">
                        <span className="side-line">借 {m(fmtDec4(tv.debit))}</span>
                        <span className="side-line">贷 {m(fmtDec4(tv.credit))}</span>
                      </span>
                    ) : hasCredit ? (
                      <span className="side-line">贷 {m(fmtDec4(tv.credit))}</span>
                    ) : (
                      <span className="side-line">借 {m(fmtDec4(tv.debit))}</span>
                    )}
                  </td>
                )
              })}
              <td />
            </tr>
          </tfoot>
        )}
      </table>
      {!parents.length && (
        <div className="empty">当前条件下没有往来余额。搜索、展开与科目范围只改变查看方式。</div>
      )}
    </div>
  )
}

function Checks({
  data,
  prefs,
  jump,
}: {
  data?: AgingReconcile
  prefs: ReturnType<typeof useDisplay>
  jump: (code: string) => void
}) {
  // 核对表须明确显示 0（差额为零是核对结论），不按显示偏好的零值横线隐藏。
  const m = (v: string | null | undefined) =>
    v == null || v === '' ? '—' : amountText(v, { ...prefs, 零值: '数字' })
  // 列与 key 取自后端 reconcile 实际 cols/colKeys；缺失时按 query.rs 当前字段顺序回退。
  const defs: [string, string][] = (() => {
    const cols = data?.cols
    const keys = data?.colKeys
    if (Array.isArray(cols) && Array.isArray(keys) && cols.length === keys.length && keys.length)
      return keys.map((k, i) => [k, cols[i]])
    return [
      ['code', '科目编码'],
      ['name', '科目名称'],
      ['dir', '方向'],
      ['opening', '对抵前期初'],
      ['dr', '对抵前借方'],
      ['cr', '对抵前贷方'],
      ['closing', '对抵前期末'],
      ['bands', '对抵后分档合计'],
      ['diff', '原账与列示差额'],
      ['postClosing', '对抵后列示'],
      ['adjust', '对抵/重分类调整'],
      ['control', '独立控制数'],
      ['controlGap', '控制差'],
    ]
  })()
  const textCols = new Set(['code', 'name', 'dir'])
  const val = (r: Record<string, any>, k: string) => {
    if (k === 'code') return r.code
    if (k === 'name') return r.name
    if (k === 'dir') return r.dir
    if (k === 'controlGap') return r.controlGap
    return r[k]
  }
  const badDiff = (r: Record<string, any>) =>
    (r.diff != null && dec4(r.diff) !== 0n) ||
    (r.controlGap != null && r.controlGap !== '' && dec4(r.controlGap) !== 0n)
  const bridges = [...(data?.yearBridges ?? []), ...(data?.yearObservations ?? [])]
  const notes = (title: string, lines?: string[]) => !!lines?.length && (
    <section className="check-notes">
      <strong>{title}</strong>
      {lines.map((line, i) => <div key={i}>{line}</div>)}
    </section>
  )
  // 核对明细保留后台原始元金额，避免万分位差额被显示偏好舍入为零。
  const money = (v: string | null, gap = false) => (
    <td className={gap && dec4(v) !== 0n ? 'num bad' : 'num'}>{v ?? '无依据'}</td>
  )
  return (
      <div className="sheet gridtop">
        {notes('阻断原因', data?.blockers)}
        <table>
          <thead>
            <tr>
              {defs.map(([k, name]) => (
                <th key={k} className={textCols.has(k) ? '' : 'num'}>
                  {name}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {(data?.rows ?? []).map((r) => (
              <tr
                key={(r.rowId ?? r.code + '|' + r.dir) as string}
                onDoubleClick={() => jump(r.code)}
                title="双击转到该科目来源"
              >
                {defs.map(([k]) => (
                  <td
                    key={k}
                    className={
                      textCols.has(k)
                        ? ''
                        : 'num ' + (badDiff(r as Record<string, any>) && (k === 'diff' || k === 'controlGap') ? 'bad' : '')
                    }
                  >
                    {textCols.has(k) ? val(r as Record<string, any>, k) : m(val(r as Record<string, any>, k))}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
          {!!data?.totals && !!data.rows.length && (
            <tfoot>
              <tr>
                {defs.map(([k], i) => {
                  const t = (data.totals as Record<string, any>)[k]
                  return (
                    <td key={k} className={textCols.has(k) ? 'totalcell' : 'num totalcell'}>
                      {i === 0 ? '合计' : textCols.has(k) ? '' : m(t)}
                    </td>
                  )
                })}
              </tr>
            </tfoot>
          )}
        </table>
        {!data && <div className="empty">正在读取原账核对…</div>}
        {notes('起算日核对明细', data?.startDetails)}
        {notes('截止日核对明细', data?.cutoffDetails)}
        {!!data?.startGaps?.length && notes('起算缺口（元）', data.startGaps.map(r =>
          r.code + '　' + (r.unknown ? '缺少依据' : r.gap)))}
        {!!bridges.length && (
          <table className="check-detail">
            <caption>跨年分户衔接（元）</caption>
            <thead><tr>
              <th>年度</th><th>原科目</th><th>往来单位</th><th>状态</th>
              <th>上年末</th><th>本年初</th><th>差额</th>
            </tr></thead>
            <tbody>{bridges.map((r, i) => (
              <tr key={i}>
                <td>{r.year}</td><td>{r.raw}</td><td>{r.unit}</td>
                <td>{r.status} · {r.blocking ? '阻断' : '仅提示'}</td>
                {money(r.previous)}{money(r.opening)}{money(r.gap, true)}
              </tr>
            ))}</tbody>
          </table>
        )}
        {!!data?.partyCutoff?.length && (
          <table className="check-detail">
            <caption>截止日分户差异（元）</caption>
            <thead><tr><th>原科目</th><th>归集科目</th><th>往来单位</th><th>原账</th><th>账龄</th><th>差额</th></tr></thead>
            <tbody>{data.partyCutoff.map((r, i) => (
              <tr key={i}>
                <td>{r.raw}</td><td>{r.code}</td><td>{r.unit}</td>
                {money(r.eod)}{money(r.aged)}{money(r.gap, true)}
              </tr>
            ))}</tbody>
          </table>
        )}
        {([['起算日', data?.subjectStart], ['截止日', data?.subjectCutoff]] as const).map(([title, rows]) =>
          !!rows?.length && (
            <table className="check-detail" key={title}>
              <caption>{title}原科目核对（元）</caption>
              <thead><tr>
                <th>原科目</th><th>归集科目</th><th>层级</th><th>依据</th>
                <th>控制数</th><th>分户合计</th><th>差额</th>
              </tr></thead>
              <tbody>{rows.map(r => (
                <tr key={r.raw}>
                  <td>{r.raw}</td><td>{r.code}</td><td>{r.top ? '顶层' : '下级'}</td><td>{r.basis}</td>
                  {money(r.control)}{money(r.parts)}{money(r.gap, true)}
                </tr>
              ))}</tbody>
            </table>
          )
        )}
        {notes('核对说明', data?.notes)}
      </div>
  )
}

const unitDays: Record<'天' | '月' | '年', number> = { 天: 1, 月: 30, 年: 365 }
type RuleBand = { unit: '天' | '月' | '年'; text: string; days: number }
function bandFromDays(days: number): RuleBand {
  return { unit: '天', text: String(days), days }
}
function bandTextOf(unit: RuleBand['unit'], days: number) {
  return String(Math.round((days / unitDays[unit]) * 10000) / 10000)
}

function RulesDrawer({
  status,
  close,
  onSaved,
}: {
  status: MainStatus
  close: () => void
  onSaved: () => Promise<void>
}) {
  // 弹窗内本地处理保存与报错：失败时提示留在抽屉里，已填内容不丢。
  const { busy, error, run } = useRun()
  // 分档以天为底层单位：年按 365 天、月按 30 天；更换显示单位只换显示，不改计算值、
  // 不触发保存或清空结果；只有明确的数值修改才改变天数。
  const [draft, step] = useState<RuleBand[]>(() =>
    (status.limitsDays ?? defaultLimits).map(bandFromDays),
  )
  const [bills, tick] = useState(!!status.includeBills)
  const [accounts, setAccounts] = useState<[string, string][]>()
  const [scope, changeScope] = useState<{ level: string; category: string }[]>(() =>
    (status.subjectScope ?? []).map((x) => ({ level: x.level, category: x.category })),
  )
  const [scopeTouched, touchedScope] = useState(false)
  const [scopeOk, confirmScope] = useState(false)
  const [accountPick, pickAccount] = useState('')
  useEffect(() => {
    let live = true
    aging
      .accounts()
      .then((x) => live && setAccounts(Array.isArray(x) ? x : []))
      .catch(() => live && setAccounts([]))
    return () => {
      live = false
    }
  }, [])
  const savedLimits = status.limitsDays ?? defaultLimits
  const invalid = draft.some((r, i) => {
    const d = r.days
    return (
      !r.text.trim() ||
      !Number.isFinite(d) ||
      !Number.isInteger(d) ||
      d < 1 ||
      d > 36500 ||
      (i > 0 && d <= draft[i - 1].days)
    )
  })
  const standard = new Set([...standardSubjects.map(([c]) => c), '1121'])
  const candidates = (accounts ?? []).filter(
    ([code, name]) =>
      code.length === 4 &&
      !standard.has(code) &&
      !name.includes('坏账准备') &&
      !name.includes('减值准备'),
  )
  const scopeBad = scope.some((x) => !x.category)
  const scopeSame = !scopeTouched
  const same = draft.map((r) => r.days).join() === savedLimits.join() && bills === !!status.includeBills && scopeSame
  function setBandText(i: number, text: string) {
    step((old) =>
      old.map((r, k) => {
        if (k !== i) return r
        const n = Number(text)
        const days = text.trim() === '' || !Number.isFinite(n) ? 0 : n * unitDays[r.unit]
        return { ...r, text, days }
      }),
    )
  }
  function setBandUnit(i: number, unit: RuleBand['unit']) {
    step((old) =>
      old.map((r, k) => (k === i ? { ...r, unit, text: bandTextOf(unit, r.days) } : r)),
    )
  }
  // 在末档前补一个可调整的上限：上限个数 +1 即档数 +1；只剩一档或空上限时也能继续增加。
  function addLimit() {
    if (draft.length === 0) return step([bandFromDays(365)])
    const hi = draft.at(-1)!.days
    const lo = draft.length > 1 ? draft.at(-2)!.days : 0
    let mid = Math.round((lo + hi) / 2)
    if (mid <= lo) mid = lo + 1
    if (mid >= hi) mid = hi - 1
    if (!Number.isInteger(mid) || mid <= lo || mid >= hi)
      return step([...draft, bandFromDays(hi + 365)])
    step([...draft.slice(0, -1), bandFromDays(mid), bandFromDays(hi)])
  }
  const start = status.startDate ?? status.defaultStart ?? ''
  const cutoff = status.cutoffDate ?? status.defaultCutoff ?? ''
  const included = status.subjects ?? standardSubjects.map(([c]) => c)
  return (
    <Drawer title="计算规则" close={close}>
      <h3>起算依据</h3>
      <p>
        取 {start} 日初余额起算，截止 {cutoff}。期初带入款按最低可确认账龄分档，实际账龄可能更长。
      </p>
      <h3>分档上限</h3>
      {!draft.length && (
        <div className="pair">
          <span>当前只有一档：不限账龄（末档不封顶）</span>
        </div>
      )}
      {draft.map((r, i) => (
        <label key={i} className="pair">
          <span>
            第 {i + 1} 档　{draft[i - 1]?.days != null ? draft[i - 1].days + 1 : 0}–
            {Number.isFinite(r.days) ? Math.round(r.days) : '?'} 天（年 365 天、月 30 天）
          </span>
          <input
            aria-label={'第' + (i + 1) + '档上限'}
            type="number"
            min={1}
            step="any"
            value={r.text}
            onChange={(e) => setBandText(i, e.target.value)}
          />
          <搜索下拉框
            aria-label={'第' + (i + 1) + '档单位'}
            value={r.unit}
            onChange={(e) => setBandUnit(i, e.target.value as RuleBand['unit'])}
          >
            <option value="天">天</option>
            <option value="月">月</option>
            <option value="年">年</option>
          </搜索下拉框>
          <button className="link" onClick={() => step(draft.filter((_, k) => k !== i))}>
            移除
          </button>
        </label>
      ))}
      <div className="pair">
        <span>
          第 {draft.length + 1} 档　
          {draft.length ? draft.at(-1)!.days + 1 + ' 天及以上（不限账龄）' : '不限账龄'}
        </span>
        <span className="rule-actions">
          <button className="link" onClick={addLimit}>
            增加档位
          </button>
          {draft.length > 0 && (
            <button className="link" onClick={() => step(draft.slice(0, -1))}>
              减少档位
            </button>
          )}
          <button
            className="link"
            onClick={() => step(defaultLimits.map(bandFromDays))}
          >
            恢复默认
          </button>
        </span>
      </div>
      {invalid && <p className="bad">请依次输入换算后递增的正整数天数（年 365 天、月 30 天）。</p>}
      <h3>纳入科目</h3>
      <p className="hint">
        本次计算纳入：{included.map(subjectLabel).join('、')}
      </p>
      {standardSubjects.map(([c, name]) => (
        <label key={c} className="choice">
          <input type="checkbox" checked disabled readOnly />
          {c}　{name}
        </label>
      ))}
      <label className="choice">
        <input type="checkbox" checked={bills} onChange={(e) => tick(e.target.checked)} />
        纳入应收票据（1121），单独列示
      </label>
      <h3>非标一级科目纳入</h3>
      <p className="hint">
        非标一级科目须集中确认类别后才纳入账龄；已保存名单会回显在下方，追加或修改时按完整名单保存，不丢失已选范围。
      </p>
      {scope.map((x, i) => (
        <div className="pair" key={x.level}>
          <span>
            {x.level}　{accounts?.find(([c]) => c === x.level)?.[1] ?? ''}
          </span>
          <搜索下拉框
            aria-label={x.level + ' 纳入类别'}
            value={x.category}
            onChange={(e) => {
              touchedScope(true)
              changeScope(scope.map((y, k) => (k === i ? { ...y, category: e.target.value } : y)))
            }}
          >
            <option value="">选择类别</option>
            {categoryNames.map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </搜索下拉框>
          <button
            className="link"
            onClick={() => {
              touchedScope(true)
              confirmScope(false)
              changeScope(scope.filter((_, k) => k !== i))
            }}
          >
            移除
          </button>
        </div>
      ))}
      <div className="pair">
        <搜索下拉框
          aria-label="添加非标科目"
          value={accountPick}
          onChange={(e) => {
            const level = e.target.value
            pickAccount('')
            if (!level || scope.some((x) => x.level === level)) return
            touchedScope(true)
            confirmScope(false)
            changeScope([...scope, { level, category: '' }])
          }}
        >
          <option value="">添加非标一级科目…</option>
          {candidates
            .filter(([code]) => !scope.some((x) => x.level === code))
            .map(([code, name]) => (
              <option key={code} value={code}>
                {code}　{name}
              </option>
            ))}
        </搜索下拉框>
      </div>
      {scopeTouched && scope.length > 0 && (
        <label className="choice">
          <input
            type="checkbox"
            checked={scopeOk}
            disabled={scopeBad}
            onChange={(e) => confirmScope(e.target.checked)}
          />
          确认以上非标一级科目按所选类别纳入账龄
        </label>
      )}
      {scopeBad && <p className="bad">请为非标科目选择纳入类别。</p>}
      {scopeTouched && scope.length > 0 && !scopeBad && !scopeOk && (
        <p className="bad">请先勾选确认非标科目纳入。</p>
      )}
      <p className="hint warn">保存更改将清空当前账龄结果，需重新计算。</p>
      {error && (
        <div className="fault" role="alert">
          {error}
        </div>
      )}
      <div className="operations">
        <button onClick={close}>取消</button>
        <button
          className="primary"
          disabled={
            busy ||
            invalid ||
            same ||
            (scopeTouched && (scopeBad || (scope.length > 0 && !scopeOk)))
          }
          onClick={() =>
            run(async () => {
              // 不提交页面透传的起止日：未手选的默认日期不固化；手选日期由后端保留。
              await agingSettings({
                save: true,
                limitsDays: draft.map((r) => Math.round(r.days)),
                includeBills: bills,
                ...(scopeTouched ? { subjectScope: scope.map((x) => ({ level: x.level, category: x.category })) } : {}),
              })
              await onSaved()
            })
          }
        >
          保存
        </button>
      </div>
    </Drawer>
  )
}

// 期初行编辑态：保留后端返回的默认档、已存分配、来源与分解身份；仅记录用户是否改动、
// 是否恢复默认、是否明确确认分解身份，保存时按这些标记转换成后端可识别的 explicit/restore/confirmed。
type OpeningEdit = AgingOpeningRow & {
  _key: string
  _touched?: boolean
  _restore?: boolean
  _confirmed?: boolean
  _imported?: boolean
}

function padBands(bands: string[] | undefined, count: number, fill?: string[]): string[] {
  return Array.from({ length: count }, (_, i) => {
    const v = bands?.[i]
    if (v != null && String(v).trim() !== '') return String(v)
    const f = fill?.[i]
    return f != null && String(f).trim() !== '' ? String(f) : '0'
  })
}

function openingEdit(r: AgingOpeningRow, i: number, count: number, fromImport: boolean): OpeningEdit {
  const fallbackDefault = [String(r.balance ?? '0'), ...Array(Math.max(0, count - 1)).fill('0')]
  const defaultBands = padBands(r.defaultBands, count, fallbackDefault)
  const bands = padBands(r.bands, count, defaultBands)
  return {
    ...r,
    defaultBands,
    bands,
    source: fromImport ? r.source || '期初导入' : r.source || '默认起算',
    _key: [r.code, r.party, r.dir, r.partyKey ?? '', i].join('|'),
    _imported: fromImport,
    _touched: false,
    _restore: false,
    // 导入预览里的 confirmed 只表示“已填编码”，不是用户确认；只有已存分解行才沿用保存状态。
    _confirmed: fromImport ? false : !!r.confirmed || (!!r.decomposed && !!r.saved),
  }
}

const cleanBand = (value: string) => {
  const s = String(value ?? '').trim().replace(/,/g, '').replace(/，/g, '')
  return s === '' || s === '-' ? '0' : s
}

function bandNumber(value: string): bigint | null {
  const s = cleanBand(value)
  if (!/^\d+(\.\d{1,4})?$/.test(s)) return null
  return dec4(s)
}

function rowCheck(r: OpeningEdit, count: number) {
  const problems: string[] = []
  if ((r.bands ?? []).length !== count) problems.push('分档列数与当前档位不一致')
  let sum = 0n
  let bad = false
  for (const v of r.bands ?? []) {
    const n = bandNumber(v)
    if (n == null) {
      bad = true
      break
    }
    sum += n
  }
  if (bad) problems.push('金额须为非负数字')
  else if (!r._restore && sum !== dec4(r.balance))
    problems.push('各档合计 ' + fmtDec4(sum) + ' 与期初余额 ' + fmtDec4(dec4(r.balance)) + ' 不符')
  if (r.decomposed || r.extra) {
    const key = String(r.partyKey ?? '').trim()
    if (!key) problems.push('分解行缺少显式身份编码')
    else if (key === String(r.party ?? '').trim()) problems.push('分解身份须填客商编码，不能以户名代替')
    else if (!r._confirmed) problems.push('分解身份尚未确认')
  }
  return problems
}

function OpeningDialog({
  labels,
  status,
  close,
  onSaved,
}: {
  labels: string[]
  status: MainStatus
  close: () => void
  onSaved: () => Promise<void>
}) {
  // 弹窗内本地保存与报错：导入/保存失败提示在弹窗内，已填分档与输入不清空。
  const { busy, error, run } = useRun()
  const [rows, setRows] = useState<OpeningEdit[]>()
  const [meta, setMeta] = useState<AgingOpening>()
  const [preview, setPreview] = useState<AgingImportPreview>()
  const [note, setNote] = useState('')
  const startDate = status.startDate ?? status.defaultStart
  const cutoffDate = status.cutoffDate ?? status.defaultCutoff
  const count = labels.length
  useEffect(() => {
    let live = true
    aging
      .opening(startDate)
      .then((x) => {
        if (!live) return
        setMeta(x)
        setRows((x.rows ?? []).map((r, i) => openingEdit(r, i, labels.length, false)))
      })
      .catch((e) => live && setNote(String(e)))
    return () => {
      live = false
    }
  }, [startDate])
  const patch = (i: number, fn: (r: OpeningEdit) => OpeningEdit) =>
    setRows((old) => old?.map((r, k) => (k === i ? fn(r) : r)))
  const change = (i: number, band: number, value: string) =>
    patch(i, (r) => ({
      ...r,
      _touched: true,
      _restore: false,
      bands: r.bands.map((v, j) => (j === band ? value : v)),
    }))
  const fullBand = (i: number, band: number) =>
    patch(i, (r) => ({
      ...r,
      _touched: true,
      _restore: false,
      bands: r.bands.map((_, j) => (j === band ? String(r.balance) : '0')),
    }))
  const restoreDefault = (i: number) =>
    patch(i, (r) => ({
      ...r,
      _touched: false,
      _restore: true,
      bands: padBands(r.defaultBands, count, [String(r.balance), ...Array(Math.max(0, count - 1)).fill('0')]),
    }))
  const confirmRow = (i: number, checked: boolean) =>
    patch(i, (r) => ({ ...r, _confirmed: checked }))
  const allProblems = (rows ?? []).flatMap((r, i) => rowCheck(r, count).map((m) => ({ i, r, m })))
  const previewBad = !!preview && preview.issues.length > 0
  const canSave = !!rows && !allProblems.length && !previewBad
  const isDefaultShape = (r: OpeningEdit) => {
    const d = padBands(r.defaultBands, count)
    return d.every((v, i) => dec4(v) === dec4(r.bands[i]))
  }
  const selectedFull = (r: OpeningEdit) => {
    const j = r.bands.findIndex((v) => dec4(v) === dec4(r.balance))
    if (j < 0) return ''
    return r.bands.every((v, k) => (k === j ? dec4(v) === dec4(r.balance) : dec4(v) === 0n)) ? String(j) : ''
  }
  const sourceText = (r: OpeningEdit) => {
    if (r._restore) return '恢复默认起算'
    if (r._touched) return r._imported || r.source === '期初导入' || r.source === '导入' ? '期初导入' : '手工'
    return r.source || '默认起算'
  }
  const sourceDetail = (r: OpeningEdit) => {
    const bits: string[] = []
    if (r.file) bits.push(r.file + (r.sheet ? ' / ' + r.sheet : '') + (r.row ? ' 第' + r.row + '行' : ''))
    if (r.basis) bits.push(r.basis)
    return bits.join(' · ')
  }
  const save = () =>
    run(async () => {
      const opening: AgingOpeningRow[] = (rows ?? []).map((r) => {
        const bandVals = r.bands.map(cleanBand)
        const importedSource = r._imported || r.source === '期初导入' || r.source === '导入'
        const source = r._restore ? '默认起算' : r._touched ? (importedSource ? '期初导入' : '手工') : r.source || '默认起算'
        const row: AgingOpeningRow = {
          code: r.code,
          name: r.name,
          party: r.party,
          dir: r.dir,
          balance: r.balance,
          bands: bandVals,
          source,
        }
        if (r._restore) row.restore = true
        if (r._touched) {
          row.explicit = true
          row.touched = true
        }
        if (importedSource || r.file || r.sheet) {
          row.source = r._imported && !r._restore ? '期初导入' : source
          if (r.file) row.file = r.file
          if (r.sheet) row.sheet = r.sheet
          if (r.row != null) row.row = r.row
          if (r.basis) row.basis = r.basis
        }
        if (r.decomposed || r.extra) {
          row.extra = true
          row.decomposed = true
          row.partyKey = r.partyKey
          if (r.file) row.file = r.file
          if (r.sheet) row.sheet = r.sheet
          if (r.row != null) row.row = r.row
          if (r.basis) row.basis = r.basis
        }
        if (r.decomposed || r.extra) row.confirmed = !!r._confirmed
        return row
      })
      await agingSettings({
        save: true,
        limitsDays: status.limitsDays ?? defaultLimits,
        includeBills: !!status.includeBills,
        opening,
      })
      await onSaved()
    })
  const controls = meta?.controls ?? []
  const gaps = meta?.gaps ?? []
  const warnings = meta?.warnings ?? []
  return (
    <dialog
      ref={(el) => el?.showModal()}
      className="pop aging-settings"
      aria-label="期初账龄设置"
      onCancel={close}
    >
      <div className="settings-body">
      <strong>期初账龄设置</strong>
      <p>
        期初余额按起算日分档。不设置时每笔余额在起算日按 0 天计龄（默认进入一年以内）；手动填写或导入后按指定档位推移，实际账龄可能更长。
      </p>
      {warnings.map((w) => (
        <div className="band note-band" key={w}>
          {w}
        </div>
      ))}
      {!!gaps.length && (
        <div className="fault" role="alert">
          期初控制数存在缺口：
          {gaps.map((g) => g.code + ' ' + g.name + '（' + g.dir + '）差 ' + g.gap).join('；')}
        </div>
      )}
      <div className="sheet settings-table">
        <table>
          <thead>
            <tr>
              <th>科目编码</th>
              <th>科目名称</th>
              <th>往来单位</th>
              <th>方向</th>
              <th className="num">期初余额</th>
              {labels.map((h) => (
                <th key={h} className="num">
                  {h}
                </th>
              ))}
              <th>整户选档</th>
              <th>来源</th>
              <th>依据 / 身份</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {(rows ?? []).map((r, i) => {
              const problems = rowCheck(r, count)
              const decomp = !!(r.decomposed || r.extra)
              return (
                <tr key={r._key} className={problems.length ? 'bad-row' : ''}>
                  <td>{r.code}</td>
                  <td>{r.name}</td>
                  <td>{r.party}</td>
                  <td>{r.dir}</td>
                  <td className="num">{r.balance}</td>
                  {labels.map((_, j) => (
                    <td key={j} className="num">
                      <input
                        aria-label={r.party + ' ' + labels[j] + '金额'}
                        value={r.bands[j] ?? '0'}
                        onChange={(e) => change(i, j, e.target.value)}
                      />
                    </td>
                  ))}
                  <td>
                    <搜索下拉框
                      aria-label={r.party + ' 整户选档'}
                      value={selectedFull(r)}
                      onChange={(e) => {
                        if (e.target.value === '') return
                        fullBand(i, +e.target.value)
                      }}
                    >
                      <option value="">手动填写</option>
                      {labels.map((h, j) => (
                        <option key={h} value={j}>
                          整户记入{h}
                        </option>
                      ))}
                    </搜索下拉框>
                  </td>
                  <td className="note">{sourceText(r)}</td>
                  <td className="note">
                    {decomp && (
                      <div>
                        分解身份编码 <strong>{r.partyKey || '（缺失）'}</strong>
                        <label className="choice">
                          <input
                            type="checkbox"
                            aria-label={r.party + ' 确认分解身份'}
                            checked={!!r._confirmed}
                            onChange={(e) => confirmRow(i, e.target.checked)}
                          />
                          已核对并确认该分解行身份
                        </label>
                      </div>
                    )}
                    {sourceDetail(r) && <div>{sourceDetail(r)}</div>}
                    {!!r.leaves?.length && r.leaves.length > 1 && (
                      <div className="dim">
                        含明细：{' '}
                        {r.leaves
                          .map((x) => x.code + ' ' + x.name + ' ' + x.dir + ' ' + x.balance)
                          .join('；')}
                      </div>
                    )}
                    {problems.length > 0 && (
                      <div className="bad-text">{problems.join('；')}</div>
                    )}
                  </td>
                  <td>
                    <button
                      className="link"
                      disabled={r._restore || (!r.saved && isDefaultShape(r) && !r._touched)}
                      onClick={() => restoreDefault(i)}
                    >
                      恢复默认
                    </button>
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
        {!rows && <p>正在读取期初分户…</p>}
      </div>
      {!!controls.length && (
        <>
          <div className="line secondary">
            <strong>期初控制数核对</strong>
            <span className="dim">按科目与方向分列，与期初分户余额核对</span>
          </div>
          <div className="sheet settings-table">
            <table>
              <thead>
                <tr>
                  <th>科目编码</th>
                  <th>科目名称</th>
                  <th>方向</th>
                  <th className="num">账面合计</th>
                  <th className="num">控制数</th>
                  <th className="num">缺口</th>
                  <th>核对</th>
                </tr>
              </thead>
              <tbody>
                {controls.map((c) => (
                  <tr key={c.code + '|' + c.dir} className={c.balanced ? '' : 'bad-row'}>
                    <td>{c.code}</td>
                    <td>{c.name}</td>
                    <td>{c.dir}</td>
                    <td className="num">{c.bookTotal}</td>
                    <td className="num">{c.controlTotal}</td>
                    <td className={'num' + (c.balanced ? '' : ' bad')}>{c.gap}</td>
                    <td>{c.balanced ? '核平' : '有缺口'}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </>
      )}
      {preview && (
        <div className="feedback">
          已读取 {preview.file} · 工作表 {preview.sheet} · 整表 {preview.rows.length} 行
          {preview.decomposed ? `（其中分解行 ${preview.decomposed} 行）` : ''}
          {preview.issues.length
            ? '，问题：' + preview.issues.join('；')
            : '，未发现格式问题'}
          {preview.decomposed ? '；分解身份须逐行勾选确认后才能保存' : ''}
        </div>
      )}
      {note && <div className="fault">{note}</div>}
      {error && (
        <div className="fault" role="alert">
          {error}
        </div>
      )}
      {allProblems.length > 0 && (
        <div className="fault" role="alert">
          {allProblems.slice(0, 4).map((x) => (
            <div key={x.i}>
              第 {x.i + 1} 行 {x.r.code} {x.r.party}：{x.m}
            </div>
          ))}
          {allProblems.length > 4 && <div>另有 {allProblems.length - 4} 行待修正</div>}
        </div>
      )}
      <p className="hint warn">保存更改将清空当前账龄结果，需重新计算。</p>
      </div>
      <div className="operations">
        <button
          onClick={() =>
            run(async () => {
              const t = await agingTemplate()
              setNote(t ? '示例已保存至 ' + t.path : '已取消保存示例')
            })
          }
        >
          下载 Excel 示例
        </button>
        <button
          onClick={() =>
            run(async () => {
              const p = await agingImport()
              if (!p) return setNote('已取消导入')
              setPreview(p)
              setRows(p.rows.map((r, i) => openingEdit(r, i, count, true)))
              setNote('')
            })
          }
        >
          导入期初表
        </button>
        <div className="spacer" />
        <button onClick={close}>取消</button>
        <button
          className="primary"
          disabled={!canSave || busy}
          onClick={save}
        >
          保存设置
        </button>
      </div>
    </dialog>
  )
}

// 核实事项类别由后端编号前缀决定（与 mod.rs kind_of_pending 一致），界面只据此限制可选判断。
function reviewKind(id: string): '票据确认' | '暂估冲回' | '转户确认' {
  if (id.startsWith('票据:')) return '票据确认'
  if (id.startsWith('暂估')) return '暂估冲回'
  return '转户确认'
}
const reviewChoices: Record<string, Decision[]> = {
  票据确认: ['承接原款', '按新款计龄', '退回待核实'],
  暂估冲回: ['退回待核实'],
  转户确认: ['承接原款', '按新款计龄', '排除', '退回待核实'],
}
const reviewKindHint: Record<string, string> = {
  票据确认: '票据确认事项只能沿用原款、按转入日计龄，或先退回核实。',
  暂估冲回: '暂估缺口只能选择退回，待按原账核对后再处理，不能直接承接或排除。',
  转户确认: '转户事项可沿用原款、按转入日计龄、排除不计入账龄，或保留待核实。',
}
type ReviewDraft = {
  pick: Decision | ''
  basis: string
  amount: string
  batch: string
  reversal: string
  orderBasis: string
  originDir: string
  sourceRow: number | ''
  targetRow: number | ''
}
function draftOf(x: AgingPending & Partial<AgingRecord>): ReviewDraft {
  const allowed = reviewChoices[reviewKind(x.id)] ?? []
  const prior = typeof x.decision === 'string' && allowed.includes(x.decision as Decision)
  return {
    pick: prior ? (x.decision as Decision) : '',
    basis: prior ? x.basis ?? '' : '',
    amount: String(x.amount ?? x.share ?? '').trim(),
    batch: x.batch ?? '',
    reversal: x.reversal ?? '',
    orderBasis: x.orderBasis ?? '',
    originDir: x.originDirection ?? '',
    sourceRow: '',
    targetRow: '',
  }
}
const needsPairPick = (x: AgingPending & Partial<AgingRecord>) =>
  !!(x.needsPair || (x.rows?.length ?? 0) > 2)
const pendingRowText = (r: AgingPendingRow) =>
  [r.voucher || '无凭证', r.date, r.party, r.codeName || r.code, r.direction, r.amount]
    .filter(Boolean)
    .join('　')
function draftProblem(x: AgingPending & Partial<AgingRecord>, d: ReviewDraft): string {
  const allowed = reviewChoices[reviewKind(x.id)] ?? []
  if (!d.pick) return '请选择判断'
  if (!allowed.includes(d.pick)) return '该类别不能选择“' + d.pick + '”'
  if (needsPairPick(x)) {
    const hasSrc = d.sourceRow !== ''
    const hasDst = d.targetRow !== ''
    if (d.pick !== '退回待核实' || hasSrc || hasDst) {
      if (!hasSrc || !hasDst) return '请明确选择转出原账行和转入原账行，不能默认取前两行'
      if (d.sourceRow === d.targetRow) return '转出原账行与转入原账行不能相同'
    }
  }
  if (d.pick !== '退回待核实' && !d.basis.trim()) return '请填写依据'
  const text = d.amount.trim()
  if (text === '') return '请填写核实金额'
  if (!/^\d+(\.\d{1,4})?$/.test(text)) return '核实金额须为非负数字（最多 4 位小数）'
  const amt = dec4(text)
  // 上限取原始可承接份额（100 中先确认 40 再改 60 仍按原 100 核），无份额时退回当前额度。
  const limit = x.share ?? x.originalAmount ?? x.amount
  const max = dec4(limit)
  if (amt > max) return '核实金额不能超过可承接份额 ' + String(limit ?? '0')
  if (d.pick !== '退回待核实' && amt <= 0n) return '核实金额须大于零'
  return ''
}

function ReviewDrawer({
  items,
  title,
  hint,
  cutoffDate,
  close,
  onSaved,
}: {
  items: (AgingPending & Partial<AgingRecord>)[]
  title: string
  hint: string
  cutoffDate?: string
  close: () => void
  onSaved: () => Promise<void>
}) {
  // 弹窗内本地保存与报错：失败提示留在抽屉里，已填判断/依据/金额不丢。
  const { busy, error, run } = useRun()
  const [drafts, changeDraft] = useState<Record<string, ReviewDraft>>(() =>
    Object.fromEntries(items.map((x) => [x.id, draftOf(x)])),
  )
  useEffect(() => {
    changeDraft((old) => {
      if (items.every((x) => old[x.id])) return old
      const next: Record<string, ReviewDraft> = {}
      for (const x of items) next[x.id] = old[x.id] ?? draftOf(x)
      return next
    })
  }, [items])
  const patch = (id: string, part: Partial<ReviewDraft>) =>
    changeDraft((old) => ({ ...old, [id]: { ...(old[id] ?? {} as ReviewDraft), ...part } }))
  if (!items.length)
    return (
      <Drawer title={title} close={close}>
        <p>当前没有待核实事项。</p>
        <p className="hint">{reviewNote}</p>
        <div className="operations">
          <button onClick={close}>返回</button>
        </div>
      </Drawer>
    )
  return (
    <Drawer title={title} close={close}>
      {error && (
        <div className="fault" role="alert">
          {error}
        </div>
      )}
      {items.map((x) => {
        const kind = reviewKind(x.id)
        const allowed = reviewChoices[kind] ?? []
        const d = drafts[x.id] ?? draftOf(x)
        const problem = draftProblem(x, d)
        const rows = x.rows ?? []
        const multi = needsPairPick(x)
        return (
          <fieldset key={x.id} data-kind={kind}>
            <legend>
              {x.code}　{x.codeName} · {x.amount} 元
            </legend>
            <p>
              <span className="band">{kind}</span>{' '}
              {x.from && (
                <>
                  {x.from} 转给 {x.to}。
                </>
              )}
              {x.voucherTo && (
                <>
                  {' '}转入凭证 {x.voucherTo}（{x.date}）。
                </>
              )}
              {x.originalVoucher && (
                <>
                  {' '}原挂账 {x.originalDate}　{x.originalVoucher}，可承接份额 {x.share} 元。
                </>
              )}
              {x.object && !x.from && !x.voucherTo && <> 对象 {x.object}。</>}
            </p>
            {x.decision && (
              <p className="hint">
                原判断：{x.decision}　原依据：{x.basis || '—'}
                {x.status ? '　状态：' + x.status : ''}
              </p>
            )}
            {x.prior && <p className="hint">更早判断：{x.prior}</p>}
            {x.share && x.amount && dec4(x.share) !== dec4(x.amount) && (
              <p className="hint">
                本次确认 {x.amount} 元，原始可承接份额 {x.share} 元（改判仍按原份额核对）。
              </p>
            )}
            {!x.decision && x.basis && <p className="hint">{x.basis}</p>}
            {multi && (
              <div className="pair-rows">
                <p className="warntext">
                  多行候选（共 {rows.length} 行原始账行，需核实）：不能默认取前两行；请核对原始凭证后明确选择转出原账行与转入原账行，保存时按金额、借贷方向与可用份额校验后才可承接。
                </p>
                <div className="candidate-list">
                  {rows.map((r) => (
                    <div key={r.row} className="candidate-row">
                      <span className="warntext">需核实</span> {pendingRowText(r)}
                    </div>
                  ))}
                </div>
                <div className="pair">
                  <label>
                    转出原账行
                    <搜索下拉框
                      aria-label="转出原账行"
                      value={d.sourceRow === '' ? '' : String(d.sourceRow)}
                      onChange={(e) =>
                        patch(x.id, { sourceRow: e.target.value ? Number(e.target.value) : '' })
                      }
                    >
                      <option value="">请选择转出原账行</option>
                      {rows.map((r) => (
                        <option key={'src-' + r.row} value={r.row}>
                          {pendingRowText(r)}
                        </option>
                      ))}
                    </搜索下拉框>
                  </label>
                  <label>
                    转入原账行
                    <搜索下拉框
                      aria-label="转入原账行"
                      value={d.targetRow === '' ? '' : String(d.targetRow)}
                      onChange={(e) =>
                        patch(x.id, { targetRow: e.target.value ? Number(e.target.value) : '' })
                      }
                    >
                      <option value="">请选择转入原账行</option>
                      {rows.map((r) => (
                        <option key={'dst-' + r.row} value={r.row}>
                          {pendingRowText(r)}
                        </option>
                      ))}
                    </搜索下拉框>
                  </label>
                </div>
              </div>
            )}
            {allowed.map((c) => (
              <label key={c} className="choice">
                <input
                  type="radio"
                  name={'承接-' + x.id}
                  checked={d.pick === c}
                  onChange={() => patch(x.id, { pick: c })}
                />
                <span>
                  {c}
                  <small>
                    {c === '承接原款' && x.originalDate
                      ? '沿用原挂账日 ' + x.originalDate
                      : c === '按新款计龄'
                        ? '按转入日 ' + (x.date || '本次转入') + ' 计龄'
                        : c === '排除'
                          ? '不计入账龄（仅转户确认可用）'
                          : '保留待核实状态并记录'}
                  </small>
                </span>
              </label>
            ))}
            <label>
              依据{' '}
              <input
                aria-label="依据"
                value={d.basis}
                onChange={(e) => patch(x.id, { basis: e.target.value })}
              />
            </label>
            <div className="pair">
              <label>
                核实金额
                <input
                  aria-label="核实金额"
                  value={d.amount}
                  onChange={(e) => patch(x.id, { amount: e.target.value })}
                />
                <small>可部分核实，不超过 {x.share ?? x.originalAmount ?? x.amount} 元</small>
              </label>
              <label>
                原批次
                <input
                  aria-label="原批次"
                  placeholder="留空由后端按原账判断"
                  value={d.batch}
                  onChange={(e) => patch(x.id, { batch: e.target.value })}
                />
              </label>
            </div>
            <div className="pair">
              <label>
                冲回原事项编号
                <input
                  aria-label="冲回原事项编号"
                  value={d.reversal}
                  onChange={(e) => patch(x.id, { reversal: e.target.value })}
                />
              </label>
              <label>
                先后顺序说明
                <input
                  aria-label="先后顺序说明"
                  placeholder="对应顺序参数，单独填写，不自动沿用核实说明"
                  value={d.orderBasis}
                  onChange={(e) => patch(x.id, { orderBasis: e.target.value })}
                />
              </label>
            </div>
            <div className="pair">
              <label>
                原款方向
                <搜索下拉框
                  aria-label="原款方向"
                  value={d.originDir}
                  onChange={(e) => patch(x.id, { originDir: e.target.value })}
                >
                  <option value="">未指定</option>
                  <option value="借方">借方</option>
                  <option value="贷方">贷方</option>
                </搜索下拉框>
              </label>
            </div>
            <p className="hint">{reviewKindHint[kind]}</p>
            {problem && d.pick && <p className="bad">{problem}</p>}
            <div className="operations">
              <button
                className="primary"
                disabled={!!problem || busy}
                onClick={() =>
                  run(async () => {
                    await agingReview({
                      id: x.id,
                      decision: d.pick as Decision,
                      basis: d.basis.trim(),
                      amount: d.amount.trim(),
                      ...(cutoffDate ? { cutoffDate } : {}),
                      ...(d.batch.trim() ? { batch: d.batch.trim() } : {}),
                      ...(d.reversal.trim() ? { reversal: d.reversal.trim() } : {}),
                      ...(d.orderBasis.trim() ? { orderBasis: d.orderBasis.trim() } : {}),
                      ...(d.originDir ? { originDirection: d.originDir } : {}),
                      ...(d.sourceRow !== '' ? { sourceRow: d.sourceRow } : {}),
                      ...(d.targetRow !== '' ? { targetRow: d.targetRow } : {}),
                    })
                    await onSaved()
                  })
                }
              >
                保存判断
              </button>
            </div>
          </fieldset>
        )
      })}
      <p className="hint">{hint}</p>
      <p className="subnote">{reviewNote}</p>
      <div className="operations">
        <button onClick={close}>取消</button>
      </div>
    </Drawer>
  )
}

export function AgingSource({
  sourcePayload,
  visible,
  revision,
  close,
  drill,
}: Props) {
  const prefs = useDisplay()
  const m = (v: string | number) => amountText(v, prefs)
  const [data, setData] = useState<AgingSources>()
  const [openingRow, setOpeningRow] = useState<AgingSourceRow>()
  const [evidence, setEvidence] = useState<AgingOpeningRow[]>()
  const [openingError, setOpeningError] = useState('')
  const [error, err] = useState('')
  const [status, setStatus] = useState<AgingStatus>()
  const payload = useMemo<AgingSourceQuery | null>(() => {
    try {
      return sourcePayload ? (JSON.parse(sourcePayload) as AgingSourceQuery) : null
    } catch {
      return null
    }
  }, [sourcePayload])
  const key = payload ? JSON.stringify(payload) : ''
  // 联查发起时主表的结果编号与截止日；来源页据此按当前日期读状态，不依赖无参默认段。
  const want =
    payload && payload.resultId && payload.cutoffDate
      ? { resultId: payload.resultId, cutoffDate: payload.cutoffDate }
      : null
  const wantKey = want ? want.resultId + '|' + want.cutoffDate : ''
  // 当前这一轮（联查上下文+版本）的状态已按当前截止日核实通过后，才允许继续查来源。
  const askKey = want ? `${wantKey}|${revision}` : ''
  const [readyFor, setReadyFor] = useState('')
  // 只有状态与发起联查时的结果编号、截止日完全一致时才允许继续查来源。
  const ctx =
    want &&
    readyFor === askKey &&
    status?.state === 'ready' &&
    status.resultId === want.resultId &&
    status.cutoffDate === want.cutoffDate
      ? want
      : undefined
  // 余额来源分页：每页最多 512 行，index 是行偏移。切换对象、日期或结果时
  // 通过 pageKey 直接回到第 1 页，不把旧页偏移带给新对象；换页签保留当前页。
  const pageKey = `${key}|${ctx?.resultId ?? ''}|${ctx?.cutoffDate ?? ''}`
  const [page, setPage] = useState<{ key: string; offset: number }>({ key: pageKey, offset: 0 })
  const offset = page.key === pageKey ? page.offset : 0
  const goPage = (next: number) => setPage({ key: pageKey, offset: Math.max(0, next) })
  // 切走对象后旧对象的页码不得在切回时复活：pageKey 变化即把页码状态归零到新对象。
  useEffect(() => {
    if (page.key !== pageKey) setPage({ key: pageKey, offset: 0 })
  }, [pageKey, page.key])
  useEffect(() => {
    setOpeningRow(undefined)
  }, [visible, revision, pageKey])
  useEffect(() => {
    if (!openingRow || !data || !visible) return
    let live = true
    setEvidence(undefined)
    setOpeningError('')
    aging.opening(data.header.startDate).then(result => {
      if (!live) return
      if (result.startDate !== data.header.startDate) throw Error('起算日已变化，请重新计算')
      setEvidence(result.rows.filter(r => r.code === openingRow.code && r.party === openingRow.unit))
    }).catch(e => live && setOpeningError(String(e)))
    return () => { live = false }
  }, [openingRow, data, visible])
  const closed = useRef(false)
  useEffect(() => {
    if (!visible) return
    setReadyFor('')
    if (!want) {
      setStatus(undefined)
      setData(undefined)
      return
    }
    let live = true
    const ask = askKey
    err('')
    setStatus((old) =>
      old && old.resultId === want.resultId && old.cutoffDate === want.cutoffDate ? old : undefined,
    )
    setData(undefined)
    aging
      .status(want.cutoffDate)
      .then((s) => {
        if (!live) return
        setStatus(s)
        if (
          s.state !== 'ready' ||
          s.resultId !== want.resultId ||
          s.cutoffDate !== want.cutoffDate
        ) {
          // 结果已被清空、替换或不再包含所查截止日：旧来源页失效，关闭页签且不用旧载荷查新结果。
          setData(undefined)
          if (!closed.current) {
            closed.current = true
            close()
          }
          return
        }
        closed.current = false
        setReadyFor(ask)
      })
      .catch((e) => {
        if (!live) return
        setStatus(undefined)
        setData(undefined)
        err(String(e))
        if (!closed.current) {
          closed.current = true
          close()
        }
      })
    return () => {
      live = false
    }
  }, [visible, revision, wantKey])
  useEffect(() => {
    if (!visible || !payload || !ctx) return
    let live = true
    err('')
    setData(undefined)
    aging
      .sources(ctx, payload, offset)
      .then((d) => live && setData(d))
      .catch((e) => {
        if (!live) return
        setData(undefined)
        err(String(e))
      })
    return () => {
      live = false
    }
  }, [visible, key, revision, ctx?.resultId, ctx?.cutoffDate, offset])
  useEffect(() => {
    if (!visible) return
    const esc = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !document.querySelector('dialog[open]')) close()
    }
    window.addEventListener('keydown', esc)
    return () => window.removeEventListener('keydown', esc)
  }, [visible])
  if (!payload)
    return (
      <section className="stage aging-sub">
        <div className="empty">没有指定要查看的余额来源。</div>
      </section>
    )
  if (!want)
    return (
      <section className="stage aging-sub">
        <div className="line">
          <button onClick={close}>返回账龄分析</button>
          <strong>余额来源</strong>
        </div>
        <div className="fault">联查缺少结果编号或截止日，请返回账龄分析重新打开余额来源。</div>
      </section>
    )
  const labels = data?.bandLabels ?? bandLabels(status?.limitsDays ?? defaultLimits)
  const h = data?.header
  function ledger(code: string) {
    if (!h) return
    const period = (date: string) => Number(date.slice(0, 7).replace('-', ''))
    setOpeningRow(undefined)
    drill({ code, from: period(h.startDate), to: period(h.cutoffDate) })
  }
  return (
    <section className="stage aging-sub">
      <div className="line">
        <button onClick={close}>返回账龄分析</button>
        <strong>余额来源</strong>
        <span className="dim">点凭证号联查原凭证，按 Esc 返回</span>
      </div>
      {status?.preview && (
        <div className="band note-band">
          {status.pendingCount
            ? '当前为核查预览口径：待核实事项尚未全部处理，金额可能随核实变化。'
            : '核查预览 · 查看核对差异请返回账龄分析。'}
        </div>
      )}
      {openingRow && h && (
        <Drawer title="期初依据" close={() => setOpeningRow(undefined)}>
          <strong>{openingRow.unit}</strong>
          <p>{h.startDate} 日初　{openingRow.code}　{openingRow.codeName}</p>
          <p>{openingRow.memo}　{openingRow.note}</p>
          {openingError ? <div className="fault">{openingError}</div>
            : !evidence ? <p>正在读取期初依据…</p>
            : !evidence.length && <p>未找到同科目、同户的期初记录，请查阅原凭证或原表。</p>}
          {evidence?.map((r, i) => (
            <section key={i}>
              <p>{r.source}　{r.dir}方 {r.balance} 元　{r.file} {r.sheet} {r.row ? '第' + r.row + '行' : ''} {r.basis}</p>
              <p>{r.bands.map((v, j) => labels[j] + ' ' + v + ' 元').join('　')}</p>
              {r.leaves?.map((l, j) => (
                <button key={j} className="link" onClick={() => ledger(l.code)}>
                  {l.code}　{l.name}　{l.dir}方 {l.balance} 元
                </button>
              ))}
            </section>
          ))}
          <button onClick={() => setOpeningRow(undefined)}>返回来源</button>
        </Drawer>
      )}
      {h && (
        <div className="band">
          对象 <strong>{h.title}</strong>　起算日 {h.startDate}　截止日 {h.cutoffDate}　档位{' '}
          {h.bandName}　金额 <b className="money num">{m(h.amount)}</b>　{h.count} 笔
        </div>
      )}
      <div className="sheet">
        <table>
          <thead>
            <tr>
              <th>往来单位</th>
              <th>科目</th>
              <th>计龄起点</th>
              <th>凭证 / 来源</th>
              <th>摘要</th>
              <th className="num">剩余金额</th>
              <th className="num">天数</th>
              <th>账龄</th>
              <th>说明</th>
            </tr>
          </thead>
          <tbody>
            {(data?.rows ?? []).map((r, i) => (
              <tr key={r.rowId ?? i} className={r.crossed ? 'bad-row' : ''}>
                <td>{r.unit}</td>
                <td>
                  <button className="ledger-link" title="查看科目明细账（起算月至截止月）" onClick={() => ledger(r.rawCode || r.code)}>
                    {r.rawCode || r.code}　{r.rawCode ? r.rawName : r.codeName}
                  </button>
                </td>
                <td>{r.from}</td>
                <td>
                  {r.voucherKey ? (
                    <button className="link" onClick={() => drill({ voucher: r.voucherKey })}>
                      {r.voucher}
                    </button>
                  ) : r.kind === '期初' ? (
                    <button className="link" onClick={() => setOpeningRow(r)}>期初依据</button>
                  ) : (
                    r.kind
                  )}
                </td>
                <td>{r.memo}</td>
                <td className="num">{m(r.amount)}</td>
                <td className="num">{r.daysText ?? r.days}</td>
                <td>{r.bandName || labels[r.band] || (r.band === -1 ? '负余额单列' : '—')}</td>
                <td className={/实际账龄/.test(r.note) ? 'warntext' : ''}>
                  {r.note}
                  {r.crossed ? '（跨档）' : ''}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        {!data && !error && <div className="empty">正在读取余额来源…</div>}
        {error && <div className="fault">{error}</div>}
      </div>
      {data && (data.total ?? 0) > 512 && (
        <div className="bar" aria-label="余额来源分页">
          <button disabled={offset <= 0} onClick={() => goPage(offset - 512)}>
            上一页
          </button>
          <span>
            第 {offset + 1}–{offset + data.rows.length} 笔 / 共 {data.total} 笔
          </span>
          <button disabled={!data.hasMore} onClick={() => goPage(offset + 512)}>
            下一页
          </button>
        </div>
      )}
    </section>
  )
}

export function AgingReviews({ visible, revision, openTab }: Props) {
  const prefs = useDisplay()
  const m = (v: string) => amountText(v, prefs)
  const [data, setData] = useState<AgingReviews>()
  const [error, err] = useState('')
  const [record, revise] = useState<AgingRecord>()
  const [item, handle] = useState<AgingPending>()
  useEffect(() => {
    if (!visible) return
    let live = true
    err('')
    aging
      .reviews()
      .then((x) => live && setData(x))
      .catch((e) => {
        if (!live) return
        err(String(e))
      })
    return () => {
      live = false
    }
  }, [visible, revision])
  return (
    <section className="stage aging-sub">
      <div className="line">
        <button onClick={() => openTab?.('余额')}>返回查账</button>
        <strong>账龄核实记录</strong>
        <div className="spacer" />
        <span className="dim">
          {data?.staleResult
            ? '旧账龄结果已失效需重算' +
              (data.pending.length ? ' · 可继续核对待办 ' + data.pending.length + ' 项' : '') +
              ' · 记录 ' +
              data.records.length +
              ' 条'
            : `待核实 ${data?.pendingCount ?? 0} 项 · 记录 ${data?.records.length ?? 0} 条`}
        </span>
      </div>
      {error && (
        <div className="fault" role="alert">
          {error}
          <button onClick={() => err('')}>知道了</button>
        </div>
      )}
      {data?.staleResult && (
        <div className="fault" role="alert">
          {data.staleMessage || '旧账龄计算结果已失效，需重新计算'}
          {!!data.pending.length &&
            '；以下 ' + data.pending.length + ' 项为按原始凭证核对后仍可继续处理的同批待办。'}
          {!data.pending.length && '；当前不能把失效结果当作 0 待办，请先重新计算账龄。'}
        </div>
      )}
      <div className="sheet">
        <table>
          <thead>
            <tr>
              <th>时间</th>
              <th>对象</th>
              <th>科目</th>
              <th className="num">金额</th>
              <th>判断</th>
              <th>依据</th>
              <th>批次 / 冲回 / 顺序依据 / 原方向</th>
              <th>状态</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {(data?.records ?? []).map((r) => (
              <tr key={r.id + r.time}>
                <td>{r.time}</td>
                <td>{r.object}</td>
                <td>
                  {r.code}　{r.codeName}
                </td>
                <td className="num">{m(r.amount)}</td>
                <td>
                  {r.decision}
                  <small className="dim">{reviewKind(r.id)}</small>
                  {r.prior && <small className="dim">上次：{r.prior}</small>}
                </td>
                <td>{r.basis}</td>
                <td className="note">
                  {[
                    r.batch ? '批次 ' + r.batch : '',
                    r.reversal ? '冲回 ' + r.reversal : '',
                    r.orderBasis ? '顺序 ' + r.orderBasis : '',
                    r.originDirection ? '方向 ' + r.originDirection : '',
                  ]
                    .filter(Boolean)
                    .join('；') || '—'}
                </td>
                <td className={r.needsReverify ? 'warntext' : ''}>
                  {r.needsReverify
                    ? (r.status ?? '').includes('核实')
                      ? r.status
                      : (r.status ?? '') + '（需重新核实）'
                    : r.status}
                </td>
                <td>
                  <button className="link" onClick={() => revise(r)}>
                    改判
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        {!data && !error && <div className="empty">正在读取核实记录…</div>}
        {data && !data.records.length && (
          <div className="empty">还没有人工核实记录。待核实事项在账龄分析页处理。</div>
        )}
      </div>
      {!!data?.pending.length && (
        <>
          <div className="line secondary">
            <strong>待核实事项</strong>
            <span className="dim">
              影响 {m(data.pendingAmount ?? '0')} 元，处理前账龄结果按预览口径提示
            </span>
          </div>
          <div className="sheet">
            <table>
              <thead>
                <tr>
                  <th>类别</th>
                  <th>转出单位</th>
                  <th>转入单位</th>
                  <th>科目</th>
                  <th className="num">金额</th>
                  <th>转入日期</th>
                  <th>转入凭证</th>
                  <th>原挂账</th>
                  <th>说明</th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {data.pending.map((x) => {
                  const rows = x.rows ?? []
                  const multi = !!(x.needsPair || rows.length > 2)
                  return (
                    <tr key={x.id}>
                      <td>
                        {reviewKind(x.id)}
                        {multi && <small className="warntext">　需核实·多行候选</small>}
                      </td>
                      <td>{multi ? '多行候选' : x.from}</td>
                      <td>{multi ? `共 ${rows.length || x.rowCount || 0} 行` : x.to}</td>
                      <td>
                        {x.code}　{x.codeName}
                      </td>
                      <td className="num">{m(x.amount)}</td>
                      <td>{multi ? '—' : x.date}</td>
                      <td>{multi ? '—' : x.voucherTo}</td>
                      <td>
                        {multi ? (
                          rows.length ? (
                            <span>
                              {rows.map((r) => (
                                <span key={r.row} className="cand-line">
                                  {r.voucher || '无凭证'}　{r.date}　{r.party}　{r.direction}　
                                  {m(r.amount)}
                                </span>
                              ))}
                            </span>
                          ) : (
                            '—'
                          )
                        ) : x.originalVoucher ? (
                          x.originalDate + '　' + x.originalVoucher
                        ) : (
                          '—'
                        )}
                      </td>
                      <td className="note">{x.basis || '—'}</td>
                      <td>
                        <button className="link" onClick={() => handle(x)}>
                          处理
                        </button>
                      </td>
                    </tr>
                  )
                })}
              </tbody>
            </table>
          </div>
        </>
      )}
      {item && (
        <ReviewDrawer
          title="核对转户"
          items={[item]}
          hint="保存后更新人工记录并清空计算结果，请回账龄页手动重算。"
          close={() => handle(undefined)}
          onSaved={async () => {
            const next = await aging.reviews()
            setData(next)
            handle(undefined)
          }}
        />
      )}
      {record && (
        <ReviewDrawer
          title="改判"
          items={[
            {
              id: record.id,
              object: record.object,
              from: record.from ?? '',
              to: record.to ?? record.object,
              code: record.code,
              codeName: record.codeName ?? '',
              amount: record.amount,
              date: record.date ?? '',
              voucherTo: record.voucherTo ?? '',
              voucherToKey: record.voucherToKey ?? '',
              originalDate: record.originalDate ?? '',
              originalVoucher: record.originalVoucher ?? '',
              originalKey: record.originalKey ?? '',
              share: record.originalAmount ?? record.share ?? record.amount,
              basis: record.basis,
              decision: record.decision,
              prior: record.prior,
              status: record.status,
              batch: record.batch,
              reversal: record.reversal,
              orderBasis: record.orderBasis,
              originDirection: record.originDirection,
            },
          ]}
          hint="改判保存后更新人工记录并清空当前账龄结果，请回账龄页手动重算。"
          close={() => revise(undefined)}
          onSaved={async () => {
            const next = await aging.reviews()
            setData(next)
            revise(undefined)
          }}
        />
      )}
      <footer className="age-footer">
        <span>核实记录独立于计算结果保存。导账后按新账重新核对，不会自动沿用旧判断。</span>
      </footer>
    </section>
  )
}
