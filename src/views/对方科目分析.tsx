import { useState, useEffect } from 'react'
import { call } from '../Import'
import type { Props } from '../Stage'
import { Money, exportSheet } from '../components/报表归属'
import { useAccounts, percent, isChildCode } from '../format'
import { readAll, type Info } from '../Workspace'
import { writeTable } from '../ledger'
type Page = { total: string; rows: string[][]; auto: boolean }
type Group = {
  code: string
  name: string
  peer: string
  peerCode: string
  debit: string
  credit: string
  count: number
  voucherCount: number
  types: string[]
}
const type = (r: string[]) =>
  !r[8] || /待核|未决/.test(r[13])
    ? '尚未确定'
    : /人工/.test(r[13])
      ? '人工确认'
      : /直接|一借一贷|一对一|两行/.test(r[13])
        ? '直接对应'
        : '按规则分配'
export function Opponent(p: Props) {
  const account = useAccounts()
  const [accounts, set] = useState<string[][]>([]),
    [code, choose] = useState(''),
    [groups, load] = useState<Group[]>([]),
    [focus, select] = useState<Group>(),
    [status, state] = useState(''),
    [error, warn] = useState(''),
    [rev, refresh] = useState(0),
    [offset, skip] = useState(0),
    [msg, say] = useState('')
  const [from, to] = p.range ?? [p.start, p.end]
  useEffect(() => {
    if (!p.visible) return
    let live = true
    async function list() {
      const tabId = p.tabId + '-list',
        info = await call<Info>('query', {
          tabId,
          q: { page: '余额', level: 99 },
        })
      const a = await readAll(tabId, info)
      if (live) {
        set(a)
        choose((x) => x || a[0]?.[0] || '')
      }
    }
    list().catch((e) => live && warn(String(e)))
    return () => {
      live = false
    }
  }, [p.revision, p.visible])
  useEffect(() => {
    if (!p.visible || !code) return
    let live = true
    select(undefined)
    skip(0)
    load([])
    warn('')
    async function query() {
      const { groups } = await call<{ groups: Group[] }>('pairGroups', {
        from,
        to,
        code,
      })
      if (live)
        load(
          groups
            .filter((g) => g.code === code || isChildCode(code, g.code))
            .sort((a, b) => +b.debit + +b.credit - +a.debit - +a.credit),
        )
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
      accountCode: g.code,
      peerCode: g.peerCode,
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
      if (s.startsWith('已完成')) refresh((n) => n + 1)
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
  const dr = groups.reduce((a, x) => a + Number(x.debit), 0),
    cr = groups.reduce((a, x) => a + Number(x.credit), 0)
  const headers = (
    focus
      ? '期间 凭证字号 摘要 对方科目 借方金额 贷方金额 对应类型 分配依据'
      : '本方科目 对方科目 借方流入 借方占比 贷方流出 贷方占比 笔数 凭证数 对应类型'
  ).split(' ')
  const detailRow = (r: string[]) => [
    r[0],
    r[1],
    r[6],
    r[16] + ' ' + r[8],
    r[10],
    r[11],
    type(r),
    r[13],
  ]
  const rows = focus
    ? detail.map(detailRow)
    : groups.map((g) => [
        g.code + ' ' + g.name,
        g.peerCode ? g.peerCode + ' ' + g.peer : '尚未确定',
        g.debit,
        dr ? percent(+g.debit / dr) : '无法计算',
        g.credit,
        cr ? percent(+g.credit / cr) : '无法计算',
        String(g.count),
        String(g.voucherCount),
        [...g.types].join('、'),
      ])
  const count = focus?.count ?? rows.length,
    size = focus ? 500 : 200
  async function output(copy: boolean) {
    try {
      const data = focus ? [] : rows
      if (focus)
        for (let i = 0; i < focus.count; i += 500) {
          const batch = await queryDetails(focus, i)
          if (+batch.total !== focus.count) throw Error('拆分结果变化，请刷新')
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
              role: /流入|流出|金额|占比/.test(h) ? 'amount' : 'text',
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
      select(groups[i])
      skip(0)
    }
  }
  return (
    <section className="stage">
      <div className="bar">
        <select
          aria-label="本方科目"
          value={code}
          onChange={(e) => choose(e.target.value)}
        >
          {accounts.map((r) => (
            <option key={r[0]} value={r[0]}>
              {account.label(r[0], r[1])}
            </option>
          ))}
        </select>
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
              skip(0)
            }}
          >
            返回去向汇总
          </button>
        ) : (
          <b>按对方科目汇总</b>
        )}
        借方 <Money v={focus?.debit ?? dr} /> 贷方{' '}
        <Money v={focus?.credit ?? cr} /> · 借贷分别计算占比{' '}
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
                key={i}
                tabIndex={0}
                onDoubleClick={() => open(i + offset)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') open(i + offset)
                }}
              >
                {r.map((raw, j) => {
                  const g = groups[i + offset]
                  const v =
                    focus && j === 3
                      ? account.label(detail[i][16], detail[i][8])
                      : !focus && j === 0
                        ? account.label(g.code, g.name)
                        : !focus && j === 1 && g.peerCode
                          ? account.label(g.peerCode, g.peer)
                          : raw
                  return (
                    <td
                      title={v}
                      key={j}
                      className={
                        /流入|流出|金额|占比|数/.test(headers[j]) ? 'num' : ''
                      }
                    >
                      {/流入|流出|金额/.test(headers[j]) ? <Money v={v} /> : v}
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
