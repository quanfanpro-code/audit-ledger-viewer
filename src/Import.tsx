import { useEffect, useRef, useState, useMemo } from 'react'
import { invoke } from '@tauri-apps/api/core'
import {
  accountDisplay,
  buildAccountHierarchy,
  amount,
  auditAmount,
  checkText,
  countText,
  periodText,
  voucherText,
} from './format'
export async function call<T>(op: string, a: object = {}) {
  const value = await invoke<T>('ledger', { op, a })
  const write = 'save' in a && a.save === true
  if (
    [
      'config',
      'tags',
      'patchMapping',
      'partyImport',
      'restorePending',
      'manual',
    ].includes(op) ||
    (op === 'analysisPrefs' && write) ||
    (op === 'reports' && (write || 'edits' in a))
  )
    window.dispatchEvent(new Event('ledger-revision'))
  return value
}
export interface Card {
  year: string
  hidden: number
  matched: string
  dimension_note?: string
  aux_groups?: { code: string; dims: string; lines: number[] }[]
  error: string
  file: string
  sheet: string
  format: string
  header: number
  depth: number
  kind: string
  fields: string[]
  labels: string[]
  sample: string[]
  period: string
  cover: string
  year_start?: boolean
  cumulative: boolean
  known: boolean
  warning: string
  org: string
  book: string
  sig: string
}
// 导入按后台逐科目返回的候选限制，批量编辑只列所有科目均可用的项目。
export function allowedItems(items: string[], options: string[][]) {
  return items.filter((k) => options.every((list) => list.includes(k)))
}
export type MappingChoice = {
  year: number
  version: string
  code: string
  item: string
}
type Mode = '更新' | '补新'
export interface Trial {
  accountNames?: [string, string][]
  mode?: Mode
  modes?: Partial<
    Record<
      Mode,
      {
        checks: string[][]
        failed: number
        saved: string[][]
        breakdown: string[][]
      }
    >
  >
  mapping?: {
    year: number
    version: string
    items: string[]
    rows: {
      code: string
      name: string
      reason: string
      item: string
      options: string[]
    }[]
  }[]
  unmapped?: number
  dimensions?: Record<
    string,
    {
      name: string
      dims: string[]
      auto: string
      rule: string
      attention: boolean
    }
  >
  org: string
  book: string
  failed: number
  uncertain: number
  checks: string[][]
  overlap: string[][]
  changes?: string[][]
  totals: string[][]
  excluded: string[][]
  direct: boolean
  cumulative: string[][]
  saved?: string[][]
  pending?: number
}
const names: Record<string, string> = {
  J: '序时账',
  B: '科目余额表',
  A: '辅助明细账',
  H: '辅助余额表',
}
const fields =
  '公司 账簿 年度 期间 日期 凭证字 凭证号 分录号 科目编码 科目名称 科目级次 一级编码 一级科目 摘要 借 贷 方向 金额 期初借 期初贷 期初方向 期初金额 年初金额 年初方向 期末借 期末贷 期末方向 期末金额 累计借 累计贷 状态 币种 汇率 原币借 原币贷 数量 单位 单价 辅助 类别 启用辅助 维度:客户 维度:部门 维度:项目 维度:产品 维度:供应商'.split(
    ' ',
  )
const format = (r: string[]) =>
  r.map((s, i) => (i === 0 && names[s] ? names[s] : s)).join('　')
function Totals({ rows }: { rows: string[][] }) {
  return (
    <table aria-label="试算金额">
      <thead>
        <tr>
          {[
            '账表类型',
            '期间',
            '行数',
            '借方金额',
            '贷方金额',
            '借贷差额',
            '覆盖与调整期',
          ].map((h) => (
            <th key={h}>{h}</th>
          ))}
        </tr>
      </thead>
      <tbody>
        {rows.map(
          ([kind, period, n, dr, cr, , , first, cover, included], i) => {
            // 试算金额固定四位，先按万分之一元作差。
            const diff =
              BigInt(dr.replace('.', '')) - BigInt(cr.replace('.', ''))
            const delta = amount(diff + 'e-4', {
              小数位: diff % 100n ? '4' : '2',
              零值: '数字',
            }).text
            const includedPeriods: string[] = JSON.parse(included || '[]')
            const extra = includedPeriods.length
              ? '已含 ' + includedPeriods.join('、')
              : period.includes('-') || +period % 100 > 12
                ? '调整期'
                : +cover < 0
                  ? '覆盖待核实'
                  : '常规期间'
            return (
              <tr key={i}>
                <td>{names[kind]}</td>
                <td>
                  {first && +first < +period ? periodText(first) + '至' : ''}
                  {periodText(period)}
                </td>
                <td>{countText(+n)}</td>
                <td>{auditAmount(dr)}</td>
                <td>{auditAmount(cr)}</td>
                <td className={diff ? 'warn' : ''}>{delta}</td>
                <td>{extra}</td>
              </tr>
            )
          },
        )}
      </tbody>
    </table>
  )
}
export function Report({ t }: { t: Trial }) {
  const groups = t.modes?.[t.mode ?? '更新']?.breakdown ?? []
  return (
    <div className="trial">
      <b>
        {t.org || '单位待确认'}　{t.book || '账簿待确认'} ·{' '}
        {t.saved && '导入前'}
        {t.failed
          ? '试算待处理 ' + countText(t.failed) + ' 项'
          : '试算无待处理事项'}
      </b>
      {!!t.failed && (
        <div className="trial-hint">
          {!t.saved && (
            <div>
              以下为导入前体检提醒，不是导入报错，不影响正常导入。可直接点“确认导入”，导完在左侧“勾稽体检”中逐项核实或一键标为已核实。
            </div>
          )}
          <strong>
            {groups
              .map(
                ([item, n]) =>
                  item +
                  ' ' +
                  countText(+n) +
                  (item === '疑似重复' ? ' 组' : ' 项'),
              )
              .join(' · ')}
          </strong>
        </div>
      )}
      {!!t.uncertain && (
        <p>有 {countText(t.uncertain)} 行的日期或金额不完整，请复核。</p>
      )}
      {!!t.unmapped && (
        <p className="warn">
          还有 {t.unmapped} 个科目未映射，报表和分析可能不完整。请到“财务报表 →
          科目映射”处理。
        </p>
      )}
      {!!t.pending && <p>{t.pending} 条旧勾选已挂起，请到体检页核对。</p>}
      {t.saved && (
        <p>
          已写入（类别、原始期间、行数）　
          {t.saved
            .map(([k, p, n]) => format([k, p, countText(+n)]))
            .join(' / ')}
        </p>
      )}
      <div className="compare">
        <Totals rows={t.totals} />
        {!!t.overlap.length && (
          <div className="warn">
            <b>原账重叠　原始期间 / 行 / 借 / 贷 / 期末净额 / 起始期</b>
            {t.overlap.map(([kind, p, n, dr, cr, end, first], i) => (
              <div key={i}>
                {format([
                  kind,
                  p,
                  countText(+n),
                  auditAmount(dr),
                  auditAmount(cr),
                  auditAmount(end),
                  first,
                ])}
              </div>
            ))}
          </div>
        )}
      </div>
      {!!t.changes?.length && (
        <p className="warn">
          逐行比对（类别、期间、旧版减少、新版增加，修改按一减一增）　
          {t.changes
            .map(([k, p, old, next, first]) =>
              format([k, p, countText(+old), countText(+next), first]),
            )
            .join(' / ')}
        </p>
      )}
      {!!t.cumulative.length && (
        <p>
          累计表有交叉，不能只补部分月份。{t.cumulative.map(format).join('，')}
        </p>
      )}
      <p>
        按整张凭证排除{'　'}
        {t.excluded
          .map(([reason, n]) => reason + ' ' + countText(+n))
          .join('、') || '无'}
      </p>
      {groups.some(([item]) => item === '疑似重复') && (
        <p>
          疑似重复表示同一张凭证里有多行科目、金额、摘要与辅助完全相同的分录。软件已全部保留原记录，绝不擅自删除，导入后可双击查看原凭证核实。
        </p>
      )}
      <div className="checks">
        {t.checks.map((r, i) => (
          <span
            className={['有差异', '待核实'].includes(r[7]) ? 'warn' : ''}
            key={i}
          >
            {r[7]} ·{' '}
            {[
              r[1],
              r[4] ? voucherText(r[4]) : periodText(r[0]),
              r[3],
              checkText(r[2]),
            ]
              .filter(Boolean)
              .join('　')}
          </span>
        ))}
      </div>
    </div>
  )
}
export const review = (cards: Card[]) =>
  call<{ cards: Card[]; trial?: Trial; error?: string }>('preview', {
    cards,
    review: true,
  })

function issue(x: Card) {
  if (!x.kind) return ''
  if (x.error || x.warning) return x.error || x.warning
  if (!x.fields.includes('科目编码')) return '请指定科目编码列'
  if (
    x.period.trim() &&
    (x.period.trim().length <= 4 ||
      (/^[0-9]+$/.test(x.period.trim()) && x.period.trim().length !== 6)) &&
    !x.fields.includes('期间')
  )
    return '请填写完整的 6 位年月'
  if (!x.period.trim() && !x.fields.some((f) => f === '期间' || f === '日期'))
    return '缺少期间，请填写 6 位年月或重新试算'
  return ''
}

function firstIssue(cards: Card[]) {
  const failed = cards.findIndex((x) => x.error)
  return failed >= 0 ? failed : cards.findIndex(issue)
}

type Run = (fn: () => Promise<void>) => void
export function ImportPanel({
  initial,
  trial,
  initialError,
  run,
  finish,
  close,
}: {
  initial: Card[]
  initialError?: string
  trial?: Trial
  run: Run
  finish: (
    mode: string,
    auto?: boolean,
    rules?: Record<string, string>,
    mapping?: MappingChoice[],
    defer?: boolean,
  ) => Promise<void>
  close: () => void
}) {
  const [cards, set] = useState(initial),
    [preview, show] = useState(trial),
    [mode, chooseMode] = useState<Mode>('更新'),
    [error, fail] = useState(initialError),
    [index, pick] = useState(() => Math.max(0, firstIssue(initial)))
  const result = preview?.modes?.[mode]
  const t =
    preview && result
      ? { ...preview, mode, failed: result.failed, checks: result.checks }
      : preview
  const [edited, setEdited] = useState(false)
  const c = cards[index]
  const detail = useRef<HTMLDivElement>(null)
  const tree = useRef<HTMLDivElement>(null)
  const groups = new Map<string, number[]>()
  cards.forEach((x, i) => {
    if (!groups.has(x.file)) groups.set(x.file, [])
    groups.get(x.file)!.push(i)
  })
  const hidden = cards.reduce((n, x) => n + x.hidden, 0)
  const pending = cards.flatMap((x, i) => (issue(x) ? [i] : []))
  const skipped = cards.filter((x) => !x.kind).length
  const problem = issue(c)
  const needsPeriod =
    !!problem &&
    /期间|年月|配套|发生额与/.test(problem) &&
    !/调整期覆盖|表头|多个期间列|已含/.test(problem)
  const advanced = /表头|单位|账簿|主体|调整期覆盖|单体账套|已含/.test(problem)
  const coverError = /调整期覆盖|已含/.test(problem)
  function locate() {
    const d = detail.current
    d?.scrollTo(0, 0)
    tree.current?.querySelector('.active')?.scrollIntoView({ block: 'nearest' })
    const input = d?.querySelector<HTMLInputElement>('[aria-invalid=true]')
    input?.focus({ preventScroll: true })
    if (
      input &&
      d &&
      input.getBoundingClientRect().bottom > d.getBoundingClientRect().bottom
    )
      input.scrollIntoView({ block: 'center' })
  }
  useEffect(locate, [index, error])
  async function retry() {
    const next = await review(cards)
    setEdited(false)
    setSelection({})
    setDefer(false)
    set(next.cards)
    chooseMode('更新')
    show(next.trial)
    fail(next.error)
    const first = firstIssue(next.cards)
    if (first >= 0) pick(first)
    requestAnimationFrame(locate)
  }
  const [auto, setAuto] = useState<boolean>()
  const [rules, setRules] = useState<Record<string, string>>({})
  const [selection, setSelection] = useState<Record<string, string>>({})
  const [defer, setDefer] = useState(false)
  const account = useMemo(
    () =>
      accountDisplay(
        buildAccountHierarchy(
          (t?.accountNames ?? []).map(([code, name]) => ({ code, name })),
        ),
      ),
    [t],
  )
  const reviews = t?.mapping ?? []
  const mappingRef = useRef<HTMLDetailsElement>(null)
  const choices: MappingChoice[] = []
  let remaining = 0
  for (const { year, version, rows } of reviews) {
    for (const { code, item } of rows) {
      const pick = selection[year + '/' + code] ?? item
      if (!pick) remaining++
      else if (pick !== item) choices.push({ year, version, code, item: pick })
    }
  }
  const blocked = remaining > 0 && !defer
  const dimensions = Object.entries(t?.dimensions ?? {}).sort(
    ([, a], [, b]) => Number(b.attention) - Number(a.attention),
  )
  const attention = dimensions.some(([, d]) => d.attention)
  function submit(mode: string) {
    const changes = Object.fromEntries(
      dimensions.flatMap(([code, d]) => {
        const value = rules[code]
        return value !== undefined &&
          value !== d.rule &&
          (!value || d.dims.includes(value))
          ? [[code, value]]
          : []
      }),
    )
    run(() => finish(mode, auto, changes, choices, defer))
  }
  useEffect(() => {
    void call<boolean>('splitOption').then(setAuto)
  }, [])
  function edit(p: Partial<Card>) {
    show(undefined)
    setEdited(true)
    fail(undefined)
    const manual =
      'period' in p || 'cumulative' in p || 'kind' in p || 'cover' in p
    set(
      cards.map((x, i) =>
        i === index
          ? {
              ...c,
              error: '',
              warning: '',
              aux_groups: [],
              dimension_note: p.fields ? '' : c.dimension_note,
              ...p,
              matched: manual ? '' : c.matched,
              known: false,
            }
          : x,
      ),
    )
  }
  const overlap = t && (t.overlap.length > 0 || t.cumulative.length > 0)
  return (
    <div className="dialog recognition" role="dialog" aria-label="识别确认卡">
      <div className="tools">
        <strong>识别确认卡</strong>
        <label>
          <input
            type="checkbox"
            disabled={auto === undefined}
            checked={!!auto}
            onChange={(e) => setAuto(e.target.checked)}
          />
          导入后后台拆分对方科目
        </label>
        {pending.length > 0 && (
          <button
            onClick={() => {
              pick(pending.find((i) => i > index) ?? pending[0])
              requestAnimationFrame(locate)
            }}
          >
            下一张待处理表
          </button>
        )}
        <div className="spacer" />
        {t && (
          <button
            className={t.failed ? 'warn' : ''}
            onClick={() =>
              detail.current
                ?.querySelector('.trial')
                ?.scrollIntoView({ block: 'start' })
            }
          >
            {t.failed
              ? '试算待处理 ' + countText(t.failed) + ' 项'
              : '查看试算结果'}
          </button>
        )}
        <button onClick={close}>取消</button>
        {!t ? (
          <button className="primary" onClick={() => run(retry)}>
            重新试算
          </button>
        ) : (
          <>
            {overlap && (
              <select
                aria-label="导入方式"
                value={mode}
                onChange={(e) => chooseMode(e.target.value as Mode)}
              >
                <option value="更新">更新</option>
                <option value="补新" disabled={!preview?.modes?.补新}>
                  {preview?.modes?.补新 ? '补新' : '没有可补的新期间'}
                </option>
              </select>
            )}
            <button
              className="primary"
              disabled={blocked}
              onClick={() => submit(mode)}
            >
              {overlap
                ? mode === '更新'
                  ? '更新重叠月份并补新'
                  : '只补新月份'
                : '确认导入'}
            </button>
          </>
        )}
      </div>
      <div className="import-summary">
        共选择 {groups.size} 个文件，识别出 {cards.length} 张可见工作表（已就绪{' '}
        {cards.length - pending.length - skipped} 张，需补充确认{' '}
        {pending.length} 张{skipped > 0 && '，已跳过 ' + skipped + ' 张'}）
        {!!reviews.length && (
          <button
            className={remaining ? 'warn' : ''}
            onClick={() => {
              if (mappingRef.current) {
                mappingRef.current.open = true
                mappingRef.current.scrollIntoView({ block: 'start' })
              }
            }}
          >
            {remaining
              ? '报表科目待映射 ' + remaining + ' 项'
              : '查看报表科目核对'}
          </button>
        )}
        {hidden > 0 && <small>已自动忽略 {hidden} 张隐藏工作表</small>}
      </div>
      <div className="import-body">
        <div className="file-tree" ref={tree}>
          {[...groups].map(([file, ids]) => (
            <section key={file}>
              <strong>{file}</strong>
              {ids.map((i) => {
                const x = cards[i],
                  problem = issue(x)
                return (
                  <button
                    key={i}
                    className={i === index ? 'active' : ''}
                    onClick={() => pick(i)}
                    aria-current={i === index}
                  >
                    <span>
                      {x.sheet}
                      <small>
                        {x.sheet !== names[x.kind] && names[x.kind]}{' '}
                        {x.period ||
                          (x.kind && x.sheet === names[x.kind] && !problem
                            ? '按原表期间'
                            : '')}
                      </small>
                    </span>
                    <b
                      className={
                        !x.kind ? 'skipped' : problem ? 'warn' : 'badge'
                      }
                    >
                      {!x.kind
                        ? '已跳过'
                        : problem
                          ? '需核对'
                          : x.aux_groups?.length
                            ? '多行汇总'
                            : x.known && x.dimension_note
                              ? '模板已补齐'
                              : '已就绪'}
                    </b>
                  </button>
                )
              })}
            </section>
          ))}
        </div>
        <div className="scroll sheet-detail" ref={detail}>
          {(problem || (error && !cards.some((x) => x.error))) && (
            <div role="alert" className="import-alert">
              <b>
                {c.file} / {c.sheet}
              </b>
              {problem || error}
              {needsPeriod && <button onClick={locate}>去填写</button>}
            </div>
          )}
          {!!reviews.length && (
            <details className="dimensions" ref={mappingRef} open>
              <summary>
                报表科目核对 ·{' '}
                {remaining ? '还需指定 ' + remaining + ' 项' : '请核对默认项目'}
              </summary>
              {reviews.map(({ year, version, rows, items }) => (
                <section key={year}>
                  <p>
                    <b>
                      {year} 年 · {version}
                    </b>
                    {!rows.length &&
                      '　该年度不适用此制度，请在财务报表中核实。'}
                  </p>
                  {!!rows.length && (
                    <div style={{ maxHeight: '25vh', overflow: 'auto' }}>
                      <table>
                        <thead>
                          <tr>
                            <th>科目编码及名称</th>
                            <th>报表项目</th>
                            <th>判断依据</th>
                          </tr>
                        </thead>
                        <tbody>
                          {rows.map(({ code, name, reason, item, options }) => {
                            const key = year + '/' + code
                            const value = selection[key] ?? item
                            return (
                              <tr key={code}>
                                <td>{account.label(code, name)}</td>
                                <td>
                                  <select
                                    aria-label={
                                      year + ' 年 ' + code + ' 报表项目'
                                    }
                                    value={value}
                                    className={!value ? 'warn' : ''}
                                    onChange={(e) =>
                                      setSelection({
                                        ...selection,
                                        [key]: e.target.value,
                                      })
                                    }
                                  >
                                    {!item && (
                                      <option value="">请选择报表项目</option>
                                    )}
                                    {allowedItems(
                                      items,
                                      options.length ? [options] : [],
                                    ).map((k) => (
                                      <option key={k} value={k}>
                                        {k}
                                        {k === item ? '（默认）' : ''}
                                      </option>
                                    ))}
                                  </select>
                                </td>
                                <td>{reason}</td>
                              </tr>
                            )
                          })}
                        </tbody>
                      </table>
                    </div>
                  )}
                </section>
              ))}
              <p>手工指定随本次导入保存，可在“财务报表 → 科目映射”修改。</p>
              {remaining > 0 && (
                <p className="warn">
                  <label>
                    <input
                      type="checkbox"
                      checked={defer}
                      onChange={(e) => setDefer(e.target.checked)}
                    />
                    稍后处理剩余 {remaining}{' '}
                    项，先导入查账。未映射时，报表和分析可能不完整。
                  </label>
                </p>
              )}
            </details>
          )}
          <div className="tools sheet-title">
            <strong>{c.sheet}</strong>表类型
            <select
              aria-label="表类型"
              value={c.kind}
              onChange={(e) => edit({ kind: e.target.value })}
            >
              <option value="">跳过此表</option>
              {Object.entries(names).map(([k, v]) => (
                <option key={k} value={k}>
                  {v}
                </option>
              ))}
            </select>
            {c.kind && !needsPeriod && (
              <small>{c.known ? '已复用模板' : '请核对原列名和样例'}</small>
            )}
          </div>
          {c.kind && c.dimension_note && <p>{c.dimension_note}</p>}
          {c.kind &&
            c.aux_groups?.map((g, i) => (
              <p key={i}>
                科目 {g.code}（{g.dims}）第 {g.lines.join('、')}{' '}
                行维度相同，保留原行并汇总取数。
              </p>
            ))}
          {c.kind && (
            <div className={'period-box' + (needsPeriod ? ' missing' : '')}>
              <label>
                {' '}
                {needsPeriod ? <b>这里需要填写 · 截止年月</b> : '截止年月'}{' '}
                <input
                  aria-label="截止年月"
                  aria-invalid={needsPeriod}
                  placeholder="202612 或 2026-AA"
                  value={c.period}
                  onChange={(e) => edit({ period: e.target.value })}
                />
              </label>
              {needsPeriod &&
                c.year &&
                ['12', '06', '03'].map((m) => (
                  <button key={m} onClick={() => edit({ period: c.year + m })}>
                    填入 {c.year + m}
                  </button>
                ))}
              {c.matched && !edited ? (
                <b className="badge">{c.matched}</b>
              ) : (
                !needsPeriod && (
                  <small>
                    {c.matched
                      ? '自动匹配结果待复核'
                      : c.fields.some((f) => f === '期间' || f === '日期')
                        ? '优先按原表期间或日期，缺少时才填。'
                        : c.cumulative
                          ? '年度累计'
                          : '单月发生额'}
                    {!t && '　修改后请重新试算。'}
                  </small>
                )
              )}
              {needsPeriod && (
                <div>
                  填 6 位年月，如 202512 表示 2025 年 12 月，202603 表示 2026 年
                  3 月。调整期写 2025-13 或 2025-AA。
                  {['B', 'H'].includes(c.kind) &&
                    '累计表请在高级设置里勾选“年度累计”。'}
                </div>
              )}
            </div>
          )}
          <details key={index} className="advanced" open={advanced || !c.kind}>
            <summary>高级识别设置（表头 / 单位账簿 / 调整期覆盖）</summary>
            <div className="tools">
              <label>
                表头第{' '}
                <input
                  type="number"
                  min={1}
                  aria-invalid={/表头/.test(problem)}
                  value={c.header}
                  onChange={(e) => edit({ header: +e.target.value })}
                />{' '}
                行
              </label>
              <label>
                共{' '}
                <input
                  type="number"
                  min={1}
                  max={8}
                  aria-invalid={/表头/.test(problem)}
                  value={c.depth}
                  onChange={(e) => edit({ depth: +e.target.value })}
                />{' '}
                行
              </label>
              <button
                onClick={() =>
                  run(async () => {
                    try {
                      edit(
                        await call<Card>('recognize', {
                          index,
                          header: c.header,
                          depth: c.depth,
                        }),
                      )
                    } catch (e) {
                      edit({ error: String(e) })
                      requestAnimationFrame(locate)
                    }
                  })
                }
              >
                重新识别表头
              </button>
              {['B', 'H'].includes(c.kind) && (
                <>
                  <label>
                    <input
                      type="checkbox"
                      checked={c.cumulative}
                      onChange={(e) => edit({ cumulative: e.target.checked })}
                    />{' '}
                    年度累计
                  </label>
                  <label>
                    12 月余额已含调整期{' '}
                    <input
                      aria-invalid={coverError}
                      placeholder="待核"
                      value={c.cover}
                      title="只填已含的调整期，例如 15、AA。不含调整填 12，不确定留空"
                      onChange={(e) => edit({ cover: e.target.value })}
                    />
                  </label>
                  <small>
                    不含填 12，已含填具体标识（如 15、AA），不确定留空。
                  </small>
                </>
              )}
            </div>
            <div className="tools">
              <label>
                单位{' '}
                <input
                  placeholder="按原表"
                  aria-invalid={/单位|主体|单体账套/.test(problem)}
                  value={c.org}
                  onChange={(e) => edit({ org: e.target.value })}
                />
              </label>
              <label>
                账簿{' '}
                <input
                  placeholder="按原表"
                  aria-invalid={/账簿|单体账套/.test(problem)}
                  value={c.book}
                  onChange={(e) => edit({ book: e.target.value })}
                />
              </label>
            </div>
          </details>
          <div className="mapping-title">
            <b>
              列对应　已识别 {c.fields.filter(Boolean).length} /{' '}
              {c.labels.length} 列
            </b>
            <small>
              按原列名和样例核对。留空的列随原表保存。自定义辅助列填“维度:类别名”。
            </small>
          </div>
          <datalist id="fields">
            {[...new Set([...fields, ...c.fields.filter(Boolean)])].map((s) => (
              <option key={s}>{s}</option>
            ))}
          </datalist>
          <div className="mapping">
            {c.labels.map((s, i) => (
              <label key={i} className={c.fields[i] ? 'mapped' : ''}>
                <b title={s}>{s}</b>
                <input
                  list="fields"
                  placeholder="未映射"
                  aria-label={s + ' 对应列'}
                  aria-invalid={
                    !!problem &&
                    !!c.fields[i] &&
                    problem.includes('多个' + c.fields[i] + '列')
                  }
                  value={c.fields[i]}
                  onChange={(e) =>
                    edit({
                      fields: c.fields.map((x, j) =>
                        i === j ? e.target.value : x,
                      ),
                    })
                  }
                />
                <small title={c.sample[i]}>{c.sample[i] || '—'}</small>
              </label>
            ))}
          </div>
          {t &&
            (dimensions.length ? (
              <details className="dimensions" open={attention}>
                <summary>
                  主往来维度核对 · {dimensions.length} 个科目
                  {!attention &&
                    '（本批未发现多维辅助核算，无需手动指定主维度）'}
                </summary>
                <p>
                  同一笔应收款既挂客户又挂项目，想按客户归集就选“客户”。通常保留自动判断即可。改动对本账套该科目的所有月份生效。
                </p>
                <div>
                  <table>
                    <thead>
                      <tr>
                        <th>科目</th>
                        <th>本批出现的辅助维度</th>
                        <th>自动识别</th>
                        <th>按哪个维度归集</th>
                      </tr>
                    </thead>
                    <tbody>
                      {dimensions.map(([code, d]) => {
                        const selected = rules[code]
                        return (
                          <tr key={code}>
                            <td>{account.label(code, d.name)}</td>
                            <td>{d.dims.join('、')}</td>
                            <td>
                              {d.auto === '待核' ? (
                                <span className="warn">待核</span>
                              ) : (
                                d.auto
                              )}
                            </td>
                            <td>
                              <select
                                aria-label={code + ' 主往来维度'}
                                value={
                                  selected === '' || d.dims.includes(selected)
                                    ? selected
                                    : d.rule
                                }
                                onChange={(e) =>
                                  setRules({ ...rules, [code]: e.target.value })
                                }
                              >
                                <option value="">自动判断</option>
                                {d.rule && !d.dims.includes(d.rule) && (
                                  <option value={d.rule}>
                                    原指定：{d.rule}（本批未出现）
                                  </option>
                                )}
                                {d.dims.map((dim) => (
                                  <option key={dim}>{dim}</option>
                                ))}
                              </select>
                            </td>
                          </tr>
                        )
                      })}
                    </tbody>
                  </table>
                </div>
              </details>
            ) : (
              <small>本批未发现多维辅助核算，无需手动指定主维度。</small>
            ))}
          {t ? (
            <>
              <p>
                {mode}试算 ·{' '}
                {result &&
                  '拟写入 ' +
                    countText(
                      result.saved.reduce((n, r) => n + Number(r[3]), 0),
                    ) +
                    ' 行 · '}
                {t.failed
                  ? '有体检提醒，可在导入后核实'
                  : overlap
                    ? '期间重叠，需手动确认导入方式'
                    : t.direct
                      ? '满足自动导入条件'
                      : '需确认模板、单位、账簿、映射或资料完整性'}
              </p>
              <Report t={t} />
            </>
          ) : (
            <p>
              请核对工作表、关键列、主体和期间。修改表头位置后请点“重新识别表头”，再重新试算。
            </p>
          )}
        </div>
      </div>
    </div>
  )
}
export type History = {
  batches: string[][]
  templates: string[][]
  dimensionOptions?: Record<string, string[]>
  history: string[][]
  rules: string[][]
}
export function Templates({
  data,
  run,
  reload,
  refresh,
  close,
}: {
  data: History
  run: Run
  reload: (ids: number[]) => Promise<void>
  refresh: () => Promise<void>
  close: () => void
}) {
  const [picked, select] = useState<number[]>([]),
    [sig, choose] = useState(''),
    [map, change] = useState<Record<string, string>>({}),
    [kind, type] = useState('')
  const options = new Set([
    '',
    ...fields,
    ...Object.values(map),
    ...(data.dimensionOptions?.[sig] ?? []),
  ])
  return (
    <div className="dialog templates">
      <div className="tools">
        <strong>原表导入模板</strong>
        <button
          disabled={!picked.length}
          className="primary"
          onClick={() => run(() => reload(picked))}
        >
          重导所选 {picked.length} 张原表
        </button>
        <div className="spacer" />
        <button onClick={close}>返回查账</button>
      </div>
      <div className="scroll">
        <p>
          {data.batches.length
            ? '点击模板查看列规则和受影响的批次。保存模板后，还要勾选账套里的原表重新导入，账里的数据才会更新。'
            : '还没有导入记录。请先点左侧“导入账簿”，导完后可以在这里改列规则、重导原表。'}
        </p>
        <div className="sheet-tabs">
          {data.templates.map(([s, m], i) => (
            <button
              key={s}
              className={s === sig ? 'active' : ''}
              onClick={() => {
                const [k, fields] = JSON.parse(m)

                choose(s)
                change(fields)
                type(k)
                select(data.batches.filter((r) => r[4] === s).map((r) => +r[0]))
              }}
            >
              模板 {i + 1} · {names[JSON.parse(m)[0]]}
            </button>
          ))}
        </div>
        {sig && (
          <>
            <div className="mapping">
              {Object.entries(map).map(([k, v]) => (
                <label key={k} className={v ? 'mapped' : ''}>
                  <b title={k}>{k}</b>
                  <select
                    aria-label={k + ' 对应列'}
                    value={v}
                    onChange={(e) => change({ ...map, [k]: e.target.value })}
                  >
                    {[...options].map((x) => (
                      <option value={x} key={x}>
                        {x || '未映射'}
                      </option>
                    ))}
                  </select>
                </label>
              ))}
            </div>
            <div className="tools">
              <button
                className="primary"
                onClick={() =>
                  run(async () => {
                    await call('template', {
                      key: sig,
                      mapping: JSON.stringify([kind, map]),
                    })
                    await refresh()
                  })
                }
              >
                保存模板
              </button>
              <button
                onClick={() => {
                  if (confirm('删除此映射模板？原账与来源数据将保留。'))
                    run(async () => {
                      await call('template', { key: sig })
                      choose('')
                      await refresh()
                    })
                }}
              >
                删除模板
              </button>
            </div>
          </>
        )}
        {data.batches.map(([id, f, s, time, k]) => (
          <label className="batch" key={id}>
            <input
              type="checkbox"
              checked={picked.includes(+id)}
              onChange={(e) =>
                select(
                  e.target.checked
                    ? [...picked, +id]
                    : picked.filter((n) => n !== +id),
                )
              }
            />
            {id}　{f} / {s}　{time} UTC　{sig === k ? '受影响' : ''}
          </label>
        ))}
        <h3>最近导入记录</h3>
        {data.history.map(([id, s]) => (
          <details key={id}>
            <summary>第 {id} 批</summary>
            <Report t={JSON.parse(s)} />
          </details>
        ))}
      </div>
    </div>
  )
}
