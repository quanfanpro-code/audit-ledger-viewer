import { 搜索下拉框 } from '../components/搜索下拉框'
import { useAccounts } from '../format'
import { Fragment, useState, useEffect } from 'react'
import type { Report } from '../Stage'
import { call, type History } from '../Import'
import { Mapping, useMapping, Money } from '../components/报表归属'
import { readAll, type Info } from '../Workspace'
import { Drawer } from '../components/Drawer'
import { readReports, withPeriods } from './财务报表'
import { decimal4, project, units4 } from './科目余额表'
export function Dimensions({ inline = false }: { inline?: boolean }) {
  const account = useAccounts()
  type Item = {
    code: string
    name: string
    dims: string[]
    auto: string
    rule: string
    status: string
  }
  const [list, set] = useState<Item[]>([]),
    [error, warn] = useState(''),
    [rev, reload] = useState(0),
    [code, pick] = useState(''),
    [undo, remember] = useState<{ key: string; rule: string }>()
  useEffect(() => {
    call<Item[]>('multiDimAccounts')
      .then(set)
      .catch((e) => warn(String(e)))
  }, [rev])
  async function save(key: string, rule: string) {
    try {
      await call('config', { key, rule })
      remember({ key, rule: list.find((x) => x.code === key)?.rule ?? '' })
      reload(rev + 1)
      warn('已保存')
    } catch (e) {
      warn(String(e))
    }
  }
  function select(item?: Item) {
    return (
      <搜索下拉框
        key={item?.code + '-' + rev}
        aria-label="主维度"
        name="rule"
        defaultValue={item?.rule ?? ''}
        onChange={(e) => {
          if (!inline && item) void save(item.code, e.target.value)
        }}
      >
        <option value="">自动 · {item?.auto || '待核'}</option>
        {item?.dims.map((k) => (
          <option key={k}>{k}</option>
        ))}
      </搜索下拉框>
    )
  }
  return (
    <>
      <div className="band">
        主维度 · 对所有年度同一编码生效 {error}
        {undo && (
          <button onClick={() => save(undo.key, undo.rule)}>撤销主维度</button>
        )}
      </div>
      {inline ? (
        <div className="pair">
          <搜索下拉框
            aria-label="明细科目"
            name="key"
            value={code}
            onChange={(e) => pick(e.target.value)}
          >
            <option value="">选择明细科目</option>
            {list.map((a) => (
              <option key={a.code} value={a.code}>
                {account.label(a.code, a.name)}
              </option>
            ))}
          </搜索下拉框>
          {select(list.find((a) => a.code === code))}
        </div>
      ) : list.length ? (
        list.map((a) => (
          <div className="pair" key={a.code}>
            <span>
              {account.label(a.code, a.name)}　{a.status} · {a.dims.join(' / ')}
            </span>
            {select(a)}
          </div>
        ))
      ) : (
        <div className="pair">没有多维科目</div>
      )}
    </>
  )
}
export const RulesCenter = withPeriods((p) => {
  const account = useAccounts()
  const groups = ['原账与导入', '财务报表', '辅助与往来', '跨年与分析']
  const years = p.years,
    [year, choose] = useState(p.latest.year),
    [group, go] = useState(
      p.initialTab === '重分类规则'
        ? 2
        : p.initialTab === '跨年科目对照'
          ? 3
          : 1,
    )
  const [data, set] = useState<(Report & { year: number })[]>([]),
    [history, get] = useState<History>(),
    [codes, mark] = useState<string[]>([]),
    [edit, show] = useState(false),
    [error, warn] = useState(''),
    [q, find] = useState(''),
    [onlyPending, filterPending] = useState(false),
    [expanded, expand] = useState<Set<string>>()
  const [name, label] = useState(''),
    [formula, write] = useState(''),
    [pending, preview] = useState<Report>(),
    [undo, remember] = useState<{
      settings: Report['settings']
      baseRev: string
    }>()
  const [prefRev, setPrefRev] = useState<number>()
  const [align, match] = useState<
      { year: number; code: string; name: string }[]
    >([]),
    [cross, check] = useState<string[]>([]),
    [alias, rename] = useState(''),
    [limit, threshold] = useState(20)
  const [balances, put] = useState(new Map<string, string[]>())
  const r = data.find((r) => r.year === year)
  const coverage = r?.coverage
  useEffect(() => {
    if (!p.visible || group !== 1 || !coverage) return
    let live = true
    const tabId = p.tabId + '-balance'
    put(new Map())
    call<Info>('query', {
      tabId,
      q: { page: '余额', from: coverage.from, to: coverage.to, level: 99 },
    })
      .then(async (info) => {
        const keys = info.colKeys!
        const fields = ['opening', 'dr', 'cr', 'closing']
        const list = await readAll(tabId, info)
        if (live)
          put(
            new Map(
              list.map((x, i) => [
                x[keys.indexOf('code')],
                project(x, keys, fields, i, true),
              ]),
            ),
          )
      })
      .catch((e) => live && warn(String(e)))
    return () => {
      live = false
    }
  }, [coverage?.from, coverage?.to, group, p.revision, p.visible, p.tabId])
  const actions = useMapping()
  const [src, source] = useState(''),
    [dir, direction] = useState(-1),
    [dst, target] = useState('')
  useEffect(() => {
    let live = true
    if (p.visible) {
      readReports(years)
        .then((x) => live && set(x.columns))
        .catch((e) => live && warn(String(e)))
      call<History>('history')
        .then((h) => live && get(h))
        .catch((e) => live && warn(String(e)))
      call<{ align?: typeof align; baseRev: number }>('analysisPrefs')
        .then((v) => {
          if (live) {
            match(v.align ?? [])
            setPrefRev(v.baseRev)
          }
        })
        .catch((e) => live && warn(String(e)))
    }
    return () => {
      live = false
    }
  }, [p.revision, p.visible])
  if (!r) return <div className="stage">{error || '正在读取规则…'}</div>
  const cfg = r.settings
  const { from, to } = r.coverage
  const amounts = new Map(r.pending.map((x) => [x.code, x]))
  const values = (k: string) => {
    const a = amounts.get(k)
    return a
      ? [a.opening, a.dr, a.cr, a.closing]
      : (balances.get(k) ?? [null, null, null, null])
  }
  const attribution = (k: string) =>
    r.accounts[k]?.item || (amounts.has(k) ? '待映射' : '余额为零 · 免映射')
  type Root = {
    code: string
    name: string
    leaves: string[]
    count: number
    pending: number
    weight: number
  }
  const roots = new Map<string, Root>()
  for (const k of group === 1 ? Object.keys(r.names) : []) {
    const info = account.rootInfo(k)
    let root = roots.get(info.code)
    if (!root) {
      root = { ...info, leaves: [], count: 0, pending: 0, weight: 0 }
      roots.set(info.code, root)
    }
    root.count++
    if (onlyPending && !amounts.has(k)) continue
    if (
      q &&
      !info.name.includes(q) &&
      !account.label(k, r.names[k]).includes(q) &&
      !(k + r.names[k]).includes(q)
    )
      continue
    root.leaves.push(k)
    if (amounts.has(k)) root.pending++
    root.weight += Math.max(...values(k).map((v) => Math.abs(Number(v) || 0)))
  }
  const visible = [...roots.values()]
    .filter((g) => g.leaves.length)
    .sort(
      (a, b) =>
        Number(!!b.pending) - Number(!!a.pending) || b.weight - a.weight,
    )
  const leaves = visible.flatMap((g) => g.leaves)
  const branches = visible.filter((g) => g.count > 1).map((g) => g.code)
  const opened = expanded ?? new Set(q || onlyPending ? branches : [])
  const allOpen = branches.every((code) => opened.has(code))
  const selected = new Set(codes)
  function checkbox(keys: string[], label: string) {
    const count = keys.reduce((n, k) => n + Number(selected.has(k)), 0)
    return (
      <input
        type="checkbox"
        aria-label={label}
        disabled={!keys.length}
        checked={!!count && count === keys.length}
        ref={(el) => {
          if (el) el.indeterminate = count > 0 && count < keys.length
        }}
        onChange={(e) => {
          const next = new Set(selected)
          for (const k of keys) {
            if (e.target.checked) next.add(k)
            else next.delete(k)
          }
          mark([...next])
        }}
      />
    )
  }
  function changeButton(keys: string[]) {
    return (
      <button
        onClick={() => {
          mark(keys)
          show(true)
        }}
      >
        改归属
      </button>
    )
  }
  function cells(keys: string[]) {
    const rows = keys.map(values)
    return rows[0].map((v, i) => {
      if (rows.length > 1) {
        let total: bigint | undefined
        for (const row of rows) {
          const value = row[i]?.replaceAll(',', '')
          if (value && /^-?\d+(\.\d+)?$/.test(value))
            total = (total ?? 0n) + units4(value)
        }
        v = total === undefined ? null : decimal4(total)
      }
      return (
        <td key={i} className="num">
          <Money v={v} />
        </td>
      )
    })
  }
  async function trial(settings: Report['settings']) {
    try {
      warn('')
      const next = await call<Report>('reports', {
        from,
        to,
        version: r!.version,
        settings,
        readOnly: true,
      })
      const reason = next.warnings.find((x) =>
        /留空，(缺少项目|公式除零)/.test(x),
      )
      if (reason) throw Error(reason)
      preview({ ...next, baseRev: r!.baseRev })
    } catch (e) {
      warn(String(e))
    }
  }
  async function save(
    settings: Report['settings'],
    baseRev: string,
    version = r!.version,
  ) {
    try {
      const updated = await call<Report>('reports', {
        from,
        to,
        settings,
        baseRev,
        version,
        save: true,
      })
      if (version === r!.version)
        remember({ settings: cfg, baseRev: updated.baseRev })
      preview(undefined)
      warn('已保存')
    } catch (e) {
      warn(String(e))
    }
  }
  async function prefs(patch: object) {
    try {
      if (prefRev == null) throw Error('请等偏好加载完毕')
      await call('analysisPrefs', { baseRev: prefRev, ...patch, save: true })
      check([])
      warn('已保存')
    } catch (e) {
      warn(String(e))
    }
  }
  const all = data.flatMap((r) => {
    const sums = new Map(r.trace.map((t) => [t[1], t[3]]))
    return Object.keys(r.names).map((code) => ({
      code,
      year: r.year,
      title: r.names[code],
      amount: sums.get(code),
      id: r.year + '-' + code,
    }))
  })
  const byName = new Map<string, Set<string>>()
  for (const a of all) {
    if (!byName.has(a.title)) byName.set(a.title, new Set())
    byName.get(a.title)!.add(a.code)
  }
  const sub = groups[group]
  const pairs = [
    ...Object.entries(r.catalog).map(([k, v]) => ({
      id: '@' + k,
      label: k,
      ...v,
    })),
    ...Object.entries(r.accounts).map(([k, v]) => ({
      id: k,
      label: k + ' ' + r.names[k],
      ...v,
    })),
  ].filter((x) => ['资产', '负债'].includes(x.kind))
  const pairLabel = (id: string) =>
    id.startsWith('@') ? id.slice(1) : account.label(id, r.names[id])
  const destinations = pairs.filter(
    (x) =>
      x.side === dir &&
      x.id !== src &&
      x.item !== pairs.find((y) => y.id === src)?.item,
  )
  const addGroup = () =>
    trial({
      ...cfg,
      groups: [
        ...cfg.groups,
        {
          source: src,
          target: dst,
          dir,
          on: true,
          group:
            pairs.find((x) => x.id === src)!.label +
            ' → ' +
            destinations.find((x) => x.id === dst)!.label,
        },
      ],
    })
  return (
    <section className="stage center">
      <div className="bar">
        {groups.map((s, i) => (
          <button
            key={s}
            aria-pressed={i === group}
            onClick={() => {
              go(i)
              warn('')
            }}
          >
            {s}
          </button>
        ))}
        <div className="spacer" />
        <搜索下拉框
          aria-label="规则年度"
          value={year}
          onChange={(e) => {
            choose(+e.target.value)
            mark([])
            expand(undefined)
            remember(undefined)
            write('')
            label('')
          }}
        >
          {years.map((a) => (
            <option key={a.year}>{a.year}</option>
          ))}
        </搜索下拉框>
        <搜索下拉框
          aria-label="适用制度"
          value={r.version}
          onChange={async (e) => {
            try {
              const version = e.target.value
              const x = await call<Report>('reports', {
                version,
                from,
                to,
                readOnly: true,
              })
              preview(x)
            } catch (e) {
              warn(String(e))
            }
          }}
        >
          {Object.entries(r.versions)
            .filter(([, a]) => a[0] <= year && (a[1] == null || year <= a[1]))
            .map(([k]) => (
              <option key={k}>{k}</option>
            ))}
        </搜索下拉框>
        {actions.button}
        {undo && (
          <button onClick={() => save(undo.settings, undo.baseRev)}>
            撤销规则
          </button>
        )}
      </div>
      {error && <div className="band">{error}</div>}
      <div className="sheet" data-group={sub}>
        {group === 0 && (
          <>
            <div className="bar">
              <b>原表导入模板</b>　{history?.templates.length} 个模板 ·{' '}
              {history?.batches.length} 张原表
              <button onClick={p.templates}>查看列映射与重导</button>
              <button
                onClick={() => call('pack').catch((e) => warn(String(e)))}
              >
                另存账套备份
              </button>
            </div>
            {history?.batches.map((b) => (
              <div className="pair" key={b[0]}>
                {b.slice(0, 4).join('　')}
              </div>
            ))}
            <div className="bar">
              <b>重导挂起记录</b>
              　唯一匹配的勾选自动恢复。来源变化的勾选、人工结转与拆分需核对。
              <button onClick={() => p.openPage('体检')}>查看待核记录</button>
              <button onClick={() => p.openPage('损益结转核对')}>
                结转核对
              </button>
              <button onClick={() => p.openPage('分配明细')}>人工拆分</button>
            </div>
          </>
        )}
        {group === 1 && (
          <>
            <div className="bar mapping-bar">
              <b>报表科目映射</b> 待映射 {amounts.size} 项
              <input
                placeholder="搜索科目"
                value={q}
                onChange={(e) => {
                  find(e.target.value)
                  expand(undefined)
                  mark([])
                }}
              />
              <label>
                <input
                  type="checkbox"
                  checked={onlyPending}
                  onChange={(e) => {
                    filterPending(e.target.checked)
                    expand(undefined)
                    mark([])
                  }}
                />
                只看待映射
              </label>
              <button
                disabled={!branches.length}
                onClick={() => expand(new Set(allOpen ? [] : branches))}
              >
                {branches.length && allOpen ? '全部收起' : '全部展开'}
              </button>
              <button disabled={!codes.length} onClick={() => show(true)}>
                批量改归属 {codes.length}
              </button>
              <button onClick={() => p.openPage('损益结转核对')}>
                损益结转核对
              </button>
            </div>
            <details>
              <summary>自定义报表公式 · 点选插入</summary>
              <div className="bar">
                <input
                  placeholder="新增公式项目"
                  value={name}
                  onChange={(e) => label(e.target.value)}
                />
                <搜索下拉框
                  value=""
                  onChange={(e) => write(formula + '[' + e.target.value + ']')}
                >
                  <option value="">选择项目或科目</option>
                  {[
                    ...new Set([...r.balance, ...r.income].map((a) => a[0])),
                  ].map((k) => (
                    <option key={k}>{k}</option>
                  ))}
                  {Object.keys(r.names).map((c) => (
                    <option key={c} value={'科目:' + c}>
                      {account.label(c, r.names[c])}
                    </option>
                  ))}
                </搜索下拉框>
                {['+', '-', '*', '/', '(', ')'].map((k) => (
                  <button key={k} onClick={() => write(formula + k)}>
                    {k}
                  </button>
                ))}
                <button onClick={() => write('')}>清空</button>
                <button
                  disabled={!name.trim() || !formula}
                  onClick={() =>
                    trial({
                      ...cfg,
                      forms: { ...cfg.forms, [name.trim()]: formula },
                    })
                  }
                >
                  预览公式
                </button>
              </div>
              <div className="band">{formula || '请从列表点选取数项目'}</div>
              {Object.entries(cfg.forms).map(([k, v]) => (
                <div key={k} className="pair">
                  <button
                    onClick={() => {
                      label(k)
                      write(v)
                    }}
                  >
                    {k} = {v}
                  </button>
                  <button
                    onClick={() =>
                      trial({
                        ...cfg,
                        forms: Object.fromEntries(
                          Object.entries(cfg.forms).filter(([n]) => n !== k),
                        ),
                      })
                    }
                  >
                    撤销公式
                  </button>
                </div>
              ))}
            </details>
            <table className="mapping-table">
              <thead>
                <tr>
                  <th>{checkbox(leaves, '全选当前筛选科目')}</th>
                  {'科目编码 科目名称 期初余额 借方发生 贷方发生 期末余额 归属项目 状态 操作'
                    .split(' ')
                    .map((h) => (
                      <th key={h}>{h}</th>
                    ))}
                </tr>
              </thead>
              <tbody>
                {visible.map(({ code, name, leaves, count, pending }) => {
                  const branch = count > 1
                  const open = opened.has(code)
                  const items = new Set(leaves.map(attribution))
                  return (
                    <Fragment key={code}>
                      {branch && (
                        <tr className="sub">
                          <td>{checkbox(leaves, '选择整类 ' + code)}</td>
                          <td>
                            <button
                              aria-label={(open ? '收起 ' : '展开 ') + code}
                              aria-expanded={open}
                              onClick={() => {
                                const next = new Set(opened)
                                if (open) next.delete(code)
                                else next.add(code)
                                expand(next)
                              }}
                            >
                              {open ? '−' : '+'}
                            </button>{' '}
                            <b>{code}</b>
                          </td>
                          <td title={name}>
                            <b>{name || '一级科目'}</b> · {leaves.length} 个明细
                          </td>
                          {cells(leaves)}
                          <td>
                            {pending
                              ? `待映射 ${pending} / ${leaves.length} 项`
                              : items.size === 1
                                ? attribution(leaves[0])
                                : `多项归属（${items.size} 项）`}
                          </td>
                          <td className={pending ? 'bad' : ''}>
                            待映射 {pending}
                          </td>
                          <td>{changeButton(leaves)}</td>
                        </tr>
                      )}
                      {(!branch || open) &&
                        leaves.map((k) => (
                          <tr key={k} className={amounts.has(k) ? 'bad' : ''}>
                            <td>{checkbox([k], '选择 ' + k)}</td>
                            <td className={branch ? 'mapping-child' : ''}>
                              {k}
                            </td>
                            <td title={account.path(k, r.names[k])}>
                              {account.name(k, r.names[k])}
                            </td>
                            {cells([k])}
                            <td>{attribution(k)}</td>
                            <td>
                              {amounts.has(k)
                                ? '待映射'
                                : !r.accounts[k]?.item
                                  ? '免映射'
                                  : cfg.maps[k]
                                    ? '人工'
                                    : '自动'}
                            </td>
                            <td>{changeButton([k])}</td>
                          </tr>
                        ))}
                    </Fragment>
                  )
                })}
              </tbody>
            </table>
          </>
        )}
        {group === 2 && (
          <>
            <Dimensions />
            <div className="bar">
              <b>往来重分类规则</b>
              <button onClick={() => p.openPage('往来重分类')}>审核底稿</button>
            </div>
            <div className="bar">
              <搜索下拉框
                aria-label="转出项目或科目"
                value={src}
                onChange={(e) => {
                  source(e.target.value)
                  target('')
                }}
              >
                <option value="">转出项目或科目</option>
                {pairs.map((x) => (
                  <option key={x.id} value={x.id}>
                    {pairLabel(x.id)}
                  </option>
                ))}
              </搜索下拉框>
              <搜索下拉框
                aria-label="余额方向"
                value={dir}
                onChange={(e) => {
                  direction(+e.target.value)
                  target('')
                }}
              >
                <option value={-1}>贷方</option>
                <option value={1}>借方</option>
              </搜索下拉框>
              <搜索下拉框
                aria-label="转入项目或科目"
                value={dst}
                onChange={(e) => target(e.target.value)}
              >
                <option value="">转入项目或科目</option>
                {destinations.map((x) => (
                  <option key={x.id} value={x.id}>
                    {pairLabel(x.id)}
                  </option>
                ))}
              </搜索下拉框>
              <button
                disabled={
                  !src ||
                  !dst ||
                  !pairs.some((x) => x.id === src) ||
                  !destinations.some((x) => x.id === dst)
                }
                onClick={addGroup}
              >
                新增规则预览
              </button>
            </div>
            {cfg.groups.map((x, i) => (
              <div key={i} className="pair">
                <label>
                  <input
                    type="checkbox"
                    checked={x.on}
                    onChange={() =>
                      trial({
                        ...cfg,
                        groups: cfg.groups.map((g, j) =>
                          i === j ? { ...x, on: !x.on } : g,
                        ),
                      })
                    }
                  />
                  {x.group}
                </label>
                {pairLabel(x.source)} · {x.dir === 1 ? '借方' : '贷方'} →
                <搜索下拉框
                  value={x.target}
                  onChange={(e) =>
                    trial({
                      ...cfg,
                      groups: cfg.groups.map((g, j) =>
                        i === j ? { ...x, target: e.target.value } : g,
                      ),
                    })
                  }
                >
                  {pairs
                    .filter((v) => v.side === x.dir || v.id === x.target)
                    .map((v) => (
                      <option key={v.id} value={v.id}>
                        {pairLabel(v.id)}
                      </option>
                    ))}
                </搜索下拉框>
              </div>
            ))}
            <div className="bar">
              <b>客商名称归并</b>
              <button onClick={() => p.openPage('往来及集中度分析')}>
                疑似更名候选 / 已归并记录
              </button>
            </div>
          </>
        )}
        {group === 3 && (
          <>
            <div className="bar">
              <b>异常波动预警</b>　变动率绝对值超过
              <搜索下拉框
                value={limit}
                onChange={(e) => threshold(+e.target.value)}
              >
                {[10, 20, 30, 50, 100].map((x) => (
                  <option key={x} value={x}>
                    {x}%
                  </option>
                ))}
              </搜索下拉框>
              <button
                onClick={() =>
                  prefs({
                    alerts: true,
                    rules: [
                      {
                        on: true,
                        join: '或',
                        groups: [
                          {
                            join: '且',
                            items: [
                              {
                                key: '变动率',
                                op: '>',
                                dir: '绝对值',
                                value: limit,
                              },
                            ],
                          },
                        ],
                      },
                    ],
                  })
                }
              >
                应用预设
              </button>
              <button onClick={() => p.openPage('趋势及异常波动分析')}>
                自定义预警条件
              </button>
            </div>
            <div className="bar">
              <b>跨年科目对照</b>
              <input
                placeholder="对照名"
                value={alias}
                onChange={(e) => rename(e.target.value)}
              />
              <button
                disabled={!alias.trim() || !cross.length}
                onClick={() =>
                  prefs({
                    align: [
                      ...align,
                      ...all
                        .filter((x) => cross.includes(x.id))
                        .map(({ code, year }) => ({
                          year,
                          code,
                          name: alias.trim(),
                        })),
                    ],
                  })
                }
              >
                合并查看
              </button>
            </div>
            <table>
              <thead>
                <tr>
                  {['选择', '年度', '编码', '科目', '取数金额', '对照名'].map(
                    (k) => (
                      <th key={k}>{k}</th>
                    ),
                  )}
                </tr>
              </thead>
              <tbody>
                {all.map((a) => {
                  const old = align.find(
                    (x) => x.year === a.year && x.code === a.code,
                  )
                  return (
                    <tr
                      key={a.id}
                      className={
                        byName.get(a.title)!.size > 1 && data.length > 1
                          ? 'sub'
                          : ''
                      }
                    >
                      <td>
                        <input
                          disabled={!!old}
                          type="checkbox"
                          checked={cross.includes(a.id)}
                          onChange={() =>
                            check(
                              cross.includes(a.id)
                                ? cross.filter((k) => k !== a.id)
                                : [...cross, a.id],
                            )
                          }
                        />
                      </td>
                      <td>{a.year}</td>
                      <td>{a.code}</td>
                      <td>{account.name(a.code, a.title)}</td>
                      <td className="num">
                        <Money v={a.amount} />
                      </td>
                      <td>
                        {old && (
                          <button
                            onClick={() =>
                              prefs({ align: align.filter((x) => x !== old) })
                            }
                          >
                            {old.name} ×
                          </button>
                        )}
                      </td>
                    </tr>
                  )
                })}
              </tbody>
            </table>
          </>
        )}
      </div>
      {edit && (
        <Drawer title="报表科目映射" close={() => show(false)}>
          <Mapping
            r={r}
            codes={codes}
            actions={actions}
            done={() => {
              show(false)
              mark([])
            }}
          />
        </Drawer>
      )}
      {pending && (
        <Drawer
          title={year + ' 年 · ' + pending.version + ' · 修改预览'}
          close={() => preview(undefined)}
        >
          {[...pending.balance, ...pending.income].map(([k, ...v]) => {
            const before = [...r.balance, ...r.income]
              .find((x) => x[0] === k)
              ?.at(-1)
            return before === v.at(-1) ? null : (
              <div className="pair" key={k}>
                {k}
                <Money v={before} /> → <Money v={v.at(-1)} />
              </div>
            )
          })}
          <div className="band">
            净利润 <Money v={r.income.find((x) => x[0] === '净利润')?.[1]} /> →{' '}
            <Money v={pending.income.find((x) => x[0] === '净利润')?.[1]} />
          </div>
          {error}
          <button
            onClick={() =>
              save(pending.settings, pending.baseRev, pending.version)
            }
          >
            确认修改
          </button>
        </Drawer>
      )}
    </section>
  )
})
