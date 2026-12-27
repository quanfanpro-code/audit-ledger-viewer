import { useState, useEffect } from 'react'
import { call } from '../Import'
import type { Props } from '../Stage'
import { Money, exportSheet } from '../components/报表归属'
import { percent } from '../format'
import { readAll, type Info } from '../Workspace'
import { writeTable } from '../ledger'
type Page = { total: string; rows: string[][]; auto: boolean }
type Group = {
  code: string
  name: string
  other: string
  dr: number
  cr: number
  v: Set<string>
  types: Set<string>
  rows: string[][]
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
      const map = new Map<string, Group>()
      for (let off = 0; live; off += 500) {
        const page = await call<Page>('pairs', { from, to, code, offset: off })
        for (const r of page.rows) {
          if (!r[4].startsWith(code)) continue
          const key = JSON.stringify([r[4], r[8]])
          if (!map.has(key))
            map.set(key, {
              code: r[4],
              name: r[5],
              other: r[8] || '尚未确定',
              dr: 0,
              cr: 0,
              v: new Set(),
              types: new Set(),
              rows: [],
            })
          const x = map.get(key)!
          x.dr += Math.round(+r[10] * 10000)
          x.cr += Math.round(+r[11] * 10000)
          x.v.add(r[14])
          x.types.add(type(r))
          x.rows.push(r)
        }
        if (off + 500 >= +page.total || !page.rows.length) break
      }
      if (live)
        load([...map.values()].sort((a, b) => b.dr + b.cr - a.dr - a.cr))
    }
    query().catch((e) => live && warn(String(e)))
    return () => {
      live = false
    }
  }, [code, from, to, p.revision, p.visible, rev])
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
  const dr = groups.reduce((a, x) => a + x.dr, 0),
    cr = groups.reduce((a, x) => a + x.cr, 0)
  const headers = (
    focus
      ? '期间 凭证字号 摘要 对方科目 借方金额 贷方金额 对应类型 分配依据'
      : '本方科目 对方科目 借方流入 借方占比 贷方流出 贷方占比 笔数 凭证数 对应类型'
  ).split(' ')
  const rows = focus
    ? focus.rows.map((r) => [
        r[0],
        r[1],
        r[6],
        r[8],
        r[10],
        r[11],
        type(r),
        r[13],
      ])
    : groups.map((g) => [
        g.code + ' ' + g.name,
        g.other,
        String(g.dr / 10000),
        dr ? percent(g.dr / dr) : '无法计算',
        String(g.cr / 10000),
        cr ? percent(g.cr / cr) : '无法计算',
        String(g.rows.length),
        String(g.v.size),
        [...g.types].join('、'),
      ])
  function open(i: number) {
    if (focus) p.drill({ voucher: focus.rows[i][14] })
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
              {r[0]} {r[1]}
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
        <button
          onClick={() =>
            writeTable([headers, ...rows]).catch((e) => warn(String(e)))
          }
        >
          复制
        </button>
        <button
          onClick={() =>
            exportSheet(p.tabId, {
              title: '对方科目分析',
              headers,
              rows,
              colMeta: headers.map((h) => ({
                role: /流入|流出|金额|占比/.test(h) ? 'amount' : 'text',
              })),
            })
              .then(say)
              .catch((e) => warn(String(e)))
          }
        >
          导出 XLSX
        </button>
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
        借方 <Money v={dr / 10000} /> 贷方 <Money v={cr / 10000} /> ·
        借贷分别计算占比 {running && <progress />}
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
            {rows.slice(offset, offset + 200).map((r, i) => (
              <tr
                key={i}
                tabIndex={0}
                onDoubleClick={() => open(i + offset)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') open(i + offset)
                }}
              >
                {r.map((v, j) => (
                  <td
                    title={v}
                    key={j}
                    className={
                      /流入|流出|金额|占比|数/.test(headers[j]) ? 'num' : ''
                    }
                  >
                    {/流入|流出|金额/.test(headers[j]) ? <Money v={v} /> : v}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
        {!rows.length && <p>暂无分配结果，请选择科目或开始全量拆分。</p>}
      </div>
      {rows.length > 200 && (
        <div className="bar">
          <button disabled={!offset} onClick={() => skip(offset - 200)}>
            上一页
          </button>
          {offset + 1}
          <button
            disabled={offset + 200 >= rows.length}
            onClick={() => skip(offset + 200)}
          >
            下一页
          </button>
        </div>
      )}
    </section>
  )
}
