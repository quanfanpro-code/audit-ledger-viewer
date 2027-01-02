import { 搜索下拉框, 多选下拉框 } from '../components/搜索下拉框'
import { useState, useEffect, useMemo, useRef } from 'react'
import { call } from '../Import'
import type { Props } from '../Stage'
import { Money, exportSheet } from '../components/报表归属'
import { accountDisplay, buildAccountHierarchy, useAccounts } from '../format'
import { decimal4, units4 } from './科目余额表'
import { readAll, type Info } from '../Workspace'
import { writeTable } from '../ledger'
type Page = { total: string; rows: string[][]; auto: boolean }
type Group = {
  code: string
  name: string
  peer: string
  peerCode: string
  parents: string[]
  level: number
  hasChildren: boolean
  debit: string
  credit: string
  count: number
  voucherCount: number
  types: string[]
}
const type = (r: string[]) =>
  !r[16] || /待核|未决/.test(r[13])
    ? '尚未确定'
    : /人工/.test(r[13])
      ? '人工确认'
      : /直接|一借一贷|一对一|两行/.test(r[13])
        ? '直接对应'
        : '按规则分配'
// 先按万分之一取整，避免大额四位小数在舍入边界丢失精度。
function share(raw: string, total: bigint) {
  if (!total) return '无法计算'
  const n = units4(raw)
  const d = total < 0n ? -total : total
  const value = ((n < 0n ? -n : n) * 10000n + d / 2n) / d
  const sign = value && n * total < 0n ? '-' : ''
  return (
    sign +
    (value / 100n).toLocaleString('zh-CN') +
    '.' +
    String(value % 100n).padStart(2, '0') +
    '%'
  )
}

function ordered(groups: Group[]) {
  const children = new Map<string | undefined, Group[]>()
  for (const g of groups) {
    const parent = g.parents.at(-1)
    if (!children.has(parent)) children.set(parent, [])
    children.get(parent)!.push(g)
  }
  const result: Group[] = []
  function visit(parent?: string) {
    const branch = children.get(parent)
    if (!branch) return
    branch.sort((a, b) => +b.debit + +b.credit - +a.debit - +a.credit)
    for (const g of branch) {
      result.push(g)
      if (g.hasChildren) visit(g.peerCode)
    }
  }
  visit()
  return result
}

function AccountPicker({
  items,
  directory,
  value,
  onChange,
}: {
  items: string[][]
  directory: ReturnType<typeof accountDisplay>
  value: string
  onChange: (code: string) => void
}) {
  const [opened, show] = useState(false),
    [showSub, setShowSub] = useState(false),
    [query, search] = useState(''),
    [index, point] = useState(0)
  const trigger = useRef<HTMLButtonElement>(null)
  const options = useRef<HTMLDivElement>(null)
  const label = ([code, name]: string[]) => directory.label(code, name)
  const selected = items.find((r) => r[0] === value)
  const pool = useMemo(() => {
    if (showSub) return items
    const top = items.filter((r) => (r[2] ? r[2] === '1' : !directory.root(r[0])))
    return top.length ? top : items
  }, [items, showSub, directory])
  const matches = useMemo(
    () =>
      pool.filter((r) =>
        [r[0], r[1], directory.raw(r[0]), label(r)]
          .join(' ')
          .toLowerCase()
          .includes(query.trim().toLowerCase()),
      ),
    [pool, query, directory],
  )
  useEffect(() => {
    options.current?.children[index]?.scrollIntoView({ block: 'nearest' })
  }, [index, opened, query, showSub])
  function finish(row?: string[]) {
    if (row) onChange(row[0])
    show(false)
    trigger.current?.focus()
  }
  const box = trigger.current?.getBoundingClientRect()
  return (
    <>
      <button
        ref={trigger}
        aria-label="本方科目"
        aria-expanded={opened}
        className="account-picker"
        title={selected ? label(selected) : ''}
        onClick={() => {
          search('')
          point(0)
          show(true)
        }}
      >
        {selected ? label(selected) : '选择本方科目'} ▾
      </button>
      {opened && box && (
        <div className="dismiss" onClick={() => finish()}>
          <div
            className="popup folder-popup subject-picker"
            style={{
              left: Math.max(5, Math.min(innerWidth - 430, box.left)),
              top: box.bottom + 2,
              maxHeight: innerHeight - box.bottom - 12,
            }}
            onClick={(e) => e.stopPropagation()}
            onKeyDown={(e) => {
              if (e.key === 'Escape' && !e.nativeEvent.isComposing) {
                e.preventDefault()
                e.stopPropagation()
                finish()
              }
            }}
          >
            <input
              autoFocus
              placeholder="搜索科目编码或名称"
              aria-label="搜索科目编码或名称"
              value={query}
              onChange={(e) => {
                search(e.target.value)
                point(0)
              }}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing) return
                if (e.key === 'Tab') {
                  finish()
                  return
                }
                if (
                  !['ArrowDown', 'ArrowUp', 'Enter', 'Escape'].includes(e.key)
                )
                  return
                e.preventDefault()
                e.stopPropagation()
                if (e.key === 'Escape') finish()
                else if (e.key === 'Enter') {
                  if (matches[index]) finish(matches[index])
                } else
                  point(
                    Math.max(
                      0,
                      Math.min(
                        matches.length - 1,
                        index + (e.key === 'ArrowUp' ? -1 : 1),
                      ),
                    ),
                  )
              }}
            />
            <label className="subject-opt">
              <input
                type="checkbox"
                checked={showSub}
                onChange={(e) => {
                  setShowSub(e.target.checked)
                  point(0)
                }}
              />
              <span>显示明细科目</span>
              <small>{matches.length} 项</small>
            </label>
            <div ref={options} className="book-list" role="listbox">
              {matches.map((r, i) => (
                <button
                  role="option"
                  aria-selected={r[0] === value}
                  className={index === i ? 'current-book' : ''}
                  key={r[0]}
                  onClick={() => finish(r)}
                >
                  {label(r)}
                </button>
              ))}
              {!matches.length && <p>没有匹配的科目</p>}
            </div>
          </div>
        </div>
      )}
    </>
  )
}

export function Opponent(p: Props) {
  const directory = useAccounts()
  const [accounts, set] = useState<string[][]>([]),
    [code, choose] = useState(''),
    [groups, load] = useState<Group[]>([]),
    [peers, setPeers] = useState<string[]>([]),
    [direction, setDirection] = useState(''),
    [mode, setMode] = useState('1'),
    [expanded, expand] = useState(new Set<string>()),
    [focus, select] = useState<Group>(),
    [status, state] = useState(''),
    [error, warn] = useState(''),
    [rev, refresh] = useState(0),
    [offset, skip] = useState(0),
    [msg, say] = useState('')
  const [from, to] = p.range ?? [p.start, p.end]
  useEffect(() => {
    setMode('1')
    setPeers([])
  }, [code, from, to])
  useEffect(() => {
    if (!p.visible) return
    let live = true
    async function list() {
      const tabId = p.tabId + '-list',
        info = await call<Info>('query', {
          tabId,
          q: {
            page: '余额',
            level: 99,
            idle: true,
            ...(from ? { from } : {}),
            ...(to ? { to } : {}),
          },
        })
      const a = await readAll(tabId, info)
      if (live) {
        set(a)
        choose((x) =>
          x && a.some((r) => r[0] === x)
            ? x
            : (a.find((r) => !r[2] || r[2] === '1')?.[0] ?? a[0]?.[0] ?? ''),
        )
      }
    }
    list().catch((e) => live && warn(String(e)))
    return () => {
      live = false
    }
  }, [p.revision, p.visible, from, to])
  useEffect(() => {
    if (!p.visible || !code) return
    let live = true
    select(undefined)
    skip(0)
    load([])
    setDirection('')
    warn('')
    async function query() {
      const { groups, accountDirection = '' } = await call<{
        groups: Group[]
        accountDirection?: string
      }>('pairGroups', {
        from,
        to,
        accountScope: code,
      })
      if (live) {
        load(ordered(groups))
        // 只在新分组返回后清理，加载中的空列表不能冲掉仍有效的选择。
        setPeers(previous => {
          if (!previous.length) return previous
          const codes = new Set(groups.map(g => g.peerCode))
          return previous.filter(code => codes.has(code))
        })
        setDirection(accountDirection)
      }
    }
    query().catch((e) => live && warn(String(e)))
    return () => {
      live = false
    }
  }, [code, from, to, p.revision, p.visible, rev])
  const [detail, setDetail] = useState<string[][]>([])
  const queryDetails = (g: Group, offset: number) =>
    call<Page>('pairs', {
      from,
      to,
      accountScope: g.code,
      peerScope: g.peerCode,
      offset,
    })
  useEffect(() => {
    setDetail([])
    if (!focus || !p.visible) return
    let live = true
    queryDetails(focus, offset)
      .then((x) => {
        if (live) setDetail(x.rows)
      })
      .catch((e) => live && warn(String(e)))
    return () => {
      live = false
    }
  }, [focus, offset, p.visible])
  async function split(a: object) {
    try {
      const s = await call<string>('split', a)
      state(s)
      if (s.startsWith('已完成') && !status.startsWith('已完成')) {
        refresh((n) => n + 1)
        window.dispatchEvent(new CustomEvent('ledger-split-done', { detail: p.bookPath }))
      }
    } catch (e) {
      warn(String(e))
    }
  }
  const running = !!status && !/已完成|取消|失败|错误|停止/.test(status)
  useEffect(() => {
    if (!running || !p.visible) return
    const timer = setInterval(() => split({}), 700)
    return () => clearInterval(timer)
  }, [running, p.visible])
  // 余额表和分级汇总可能补出原始目录里没有的一级科目。
  const account = useMemo(
    () =>
      accountDisplay(
        buildAccountHierarchy([
          ...accounts.map(([code, name]) => ({
            code,
            name: directory.raw(code) || name,
          })),
          ...groups.map((g) => ({
            code: g.peerCode,
            name: directory.raw(g.peerCode) || g.peer,
          })),
        ]),
      ),
    [accounts, groups, directory],
  )
  // 选中的上级已含其下级，汇总时只取最上层，避免同一金额重复统计。
  const selectedPeers = new Set(peers)
  const roots = groups.filter(g => peers.length
    ? selectedPeers.has(g.peerCode) && !g.parents.some(k => selectedPeers.has(k))
    : g.level === 1)
  const dr = roots.reduce((a, x) => a + units4(x.debit), 0n),
    cr = roots.reduce((a, x) => a + units4(x.credit), 0n)
  const levels = Array.from(
    { length: groups.reduce((n, g) => Math.max(n, g.level), 1) },
    (_, i) => i + 1,
  )
  const flat = mode === 'leaf' || mode.startsWith('exact')
  const opened = (g: Group) =>
    mode === 'custom'
      ? expanded.has(g.peerCode)
      : mode === '99' || g.level < Number(mode)
  const visible = groups.filter((g) => {
    if (peers.length) {
      if (selectedPeers.has(g.peerCode)) return true
      if (!g.parents.some(k => selectedPeers.has(k))) return false
    }
    if (mode === 'leaf') return !g.hasChildren
    if (flat) return mode === 'exact' + g.level
    if (mode === 'custom') return g.parents.every((k) => expanded.has(k))
    return mode === '99' || g.level <= Number(mode)
  })
  function changeLevel(value: string, node?: Group) {
    if (value === 'custom') {
      const next =
        mode === 'custom'
          ? new Set(expanded)
          : new Set(
              groups
                .filter((g) => g.hasChildren && opened(g))
                .map((g) => g.peerCode),
            )
      if (node) {
        node.parents.forEach((k) => next.add(k))
        if (opened(node)) next.delete(node.peerCode)
        else next.add(node.peerCode)
      }
      expand(next)
    }
    setMode(value === 'reset' ? '1' : value)
    if (!node) skip(0)
  }
  const own = account.label(code, account.raw(code) || groups[0]?.name)
  const [drLabel, crLabel] =
    direction === '借'
      ? ['借方流入', '贷方流出']
      : direction === '贷'
        ? ['借方流出', '贷方流入']
        : ['借方发生', '贷方发生']
  const headers = focus
    ? '期间 凭证字号 摘要 本方科目 对方科目 借方金额 贷方金额 对应类型 分配依据'.split(
        ' ',
      )
    : [
        '本方科目',
        '对方科目',
        drLabel,
        '借方占比',
        crLabel,
        '贷方占比',
        '笔数',
        '凭证数',
        '对应类型',
      ]
  const detailRow = (r: string[]) => [
    r[0],
    r[1],
    r[6],
    account.label(r[4], r[5]),
    r[16] ? account.label(r[16], r[8]) : '尚未确定',
    r[10],
    r[11],
    type(r),
    r[13],
  ]
  const rows = focus
    ? detail.map(detailRow)
    : visible.map((g) => [
        own,
        !g.peerCode
          ? '尚未确定'
          : flat
            ? account.label(g.peerCode, g.peer)
            : g.peerCode + ' ' + g.peer,
        g.debit,
        share(g.debit, dr),
        g.credit,
        share(g.credit, cr),
        String(g.count),
        String(g.voucherCount),
        g.types.join('、'),
      ])
  const count = focus?.count ?? rows.length,
    size = focus ? 500 : 200
  async function output(copy: boolean) {
    try {
      const data = focus ? [] : rows
      if (focus)
        for (let i = 0; i < focus.count; i += 500) {
          const batch = await queryDetails(focus, i)
          if (
            +batch.total !== focus.count ||
            batch.rows.length !== Math.min(500, focus.count - i)
          )
            throw Error('拆分结果变化，请刷新')
          data.push(...batch.rows.map(detailRow))
        }
      if (copy) await writeTable([headers, ...data])
      else
        say(
          await exportSheet(p.tabId, {
            title: '对方科目分析',
            headers,
            rows: data,
            colMeta: headers.map((h) => ({
              role: /流入|流出|发生|金额|占比/.test(h) ? 'amount' : 'text',
            })),
          }),
        )
    } catch (e) {
      warn(String(e))
    }
  }
  function open(i: number) {
    if (focus) p.drill({ voucher: detail[i - offset][14] })
    else {
      select(visible[i])
      skip(0)
    }
    warn('')
  }
  return (
    <section className="stage">
      <div className="bar">
        <AccountPicker
          items={accounts}
          directory={account}
          value={code}
          onChange={choose}
        />
        {!focus && (
          <多选下拉框
            aria-label="对方科目多选"
            clearValue="*"
            values={peers}
            onChange={setPeers}
          >
            <option value="*">所有对方科目</option>
            {groups.map(g => (
              <option key={g.peerCode} value={g.peerCode}>
                {g.peerCode ? account.label(g.peerCode, g.peer) : '尚未确定'}
              </option>
            ))}
          </多选下拉框>
        )}
        {!focus && (
          <搜索下拉框
            aria-label="对方科目级次"
            value={mode}
            onChange={(e) => changeLevel(e.target.value)}
          >
            {levels.map((n) => (
              <option key={n} value={n}>
                {n === 1 ? '显示到一级' : '显示到 ' + n + ' 级'}
              </option>
            ))}
            <option value="99">全部展开</option>
            <option value="reset">全部收缩</option>
            <option value="leaf">只看末级</option>
            <optgroup label="只看指定级次">
              {levels.map((n) => (
                <option key={n} value={'exact' + n}>
                  只看第 {n} 级
                </option>
              ))}
            </optgroup>
            <option value="custom">自定义展开</option>
          </搜索下拉框>
        )}
        {[from, to].map((n, i) => (
          <input
            type="month"
            key={i}
            value={String(n).slice(0, 4) + '-' + String(n).slice(4)}
            onChange={(e) => {
              const v = +e.target.value.replace('-', '')
              if (v) p.setRange(i ? [from, v] : [v, to])
            }}
          />
        ))}
        <button
          onClick={() => split(running ? { stop: true } : { start: true })}
        >
          {running ? '取消任务' : '开始全量拆分'}
        </button>
        <button onClick={() => p.openPage('分配明细')}>分配明细</button>
        <button onClick={() => p.openPage('损益结转核对')}>结转依据</button>
        <button onClick={() => output(true)}>复制</button>
        <button onClick={() => output(false)}>导出 XLSX</button>
      </div>
      <div className="band">
        {focus ? (
          <button
            onClick={() => {
              select(undefined)
              warn('')
              skip(0)
            }}
          >
            返回去向汇总
          </button>
        ) : (
          <b>按对方科目汇总</b>
        )}
        借方 <Money v={focus?.debit ?? decimal4(dr)} /> 贷方{' '}
        <Money v={focus?.credit ?? decimal4(cr)} /> · 借贷分别计算占比{' '}
        {running && <progress />}
        <span>{status}</span>
        {msg}
      </div>
      {error && <div className="fault">{error}</div>}
      <div className="sheet">
        <table>
          <thead>
            <tr>
              {headers.map((h) => (
                <th key={h}>{h}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {(focus ? rows : rows.slice(offset, offset + size)).map((r, i) => (
              <tr
                key={focus ? i : visible[i + offset].peerCode}
                className={
                  !focus && visible[i + offset].level === 1 ? 'summary' : ''
                }
                tabIndex={0}
                onDoubleClick={() => open(i + offset)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && e.target === e.currentTarget)
                    open(i + offset)
                }}
              >
                {r.map((v, j) => {
                  const g =
                    !focus && !flat && j === 1 ? visible[i + offset] : undefined
                  return (
                    <td
                      title={v}
                      key={j}
                      className={
                        /流入|流出|发生|金额|占比|数/.test(headers[j])
                          ? 'num'
                          : ''
                      }
                    >
                      {g ? (
                        <span style={{ paddingLeft: (g.level - 1) * 14 }}>
                          {g.hasChildren ? (
                            <button
                              className="branch-toggle"
                              aria-label={
                                (opened(g) ? '收起 ' : '展开 ') + g.peerCode
                              }
                              aria-expanded={opened(g)}
                              onDoubleClick={(e) => e.stopPropagation()}
                              onClick={(e) => {
                                e.stopPropagation()
                                changeLevel('custom', g)
                              }}
                            >
                              {opened(g) ? '−' : '+'}
                            </button>
                          ) : (
                            <i className="branch-space" />
                          )}
                          {v}
                        </span>
                      ) : /流入|流出|发生|金额/.test(headers[j]) ? (
                        <Money v={v} />
                      ) : (
                        v
                      )}
                    </td>
                  )
                })}
              </tr>
            ))}
          </tbody>
        </table>
        {!rows.length && <p>暂无分配结果，请选择科目或开始全量拆分。</p>}
      </div>
      {count > size && (
        <div className="bar">
          <button disabled={!offset} onClick={() => skip(offset - size)}>
            上一页
          </button>
          {offset + 1}
          <button
            disabled={offset + size >= count}
            onClick={() => skip(offset + size)}
          >
            下一页
          </button>
        </div>
      )}
    </section>
  )
}
