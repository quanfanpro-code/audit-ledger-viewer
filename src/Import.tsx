import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
export const call = <T,>(op: string, a: object = {}) =>
  invoke<T>('ledger', { op, a })
export interface Card {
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
  cumulative: boolean
  known: boolean
  warning: string
  org: string
  book: string
  sig: string
}
export interface Trial {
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
  '公司 账簿 年度 期间 日期 凭证字 凭证号 分录号 科目编码 科目名称 摘要 借 贷 方向 金额 期初借 期初贷 期初方向 期初金额 年初金额 年初方向 期末借 期末贷 期末方向 期末金额 累计借 累计贷 状态 币种 汇率 原币借 原币贷 数量 单位 单价 辅助 类别 启用辅助 维度:客户 维度:部门 维度:项目 维度:产品 维度:供应商'.split(
    ' ',
  )
const format = (r: string[]) =>
  r.map((s, i) => (i === 0 && names[s] ? names[s] : s)).join('　')
export function Report({ t }: { t: Trial }) {
  return (
    <div className="trial">
      <b>
        {t.org || '单位待确认'}　{t.book || '账簿待确认'} · {t.saved && '导入前'}
        {t.failed ? '试算差异或缺项 ' + t.failed + ' 项' : '试算未发现差异'}
      </b>
      {!!t.uncertain && (
        <p>有 {t.uncertain} 行涉及辅助账、日期、金额或调整期覆盖，请复核。</p>
      )}
      {!!t.pending && <p>{t.pending} 条旧勾选已挂起，请到体检页核对。</p>}
      {t.saved && (
        <p>已写入（类别、原始期间、行数）　{t.saved.map(format).join(' / ')}</p>
      )}
      <div className="compare">
        <div>
          <b>本批　原始期间 / 有效行 / 借 / 贷 / 期末净额 / 来源序号</b>
          {t.totals.map((r, i) => (
            <div key={i}>{format(r)}</div>
          ))}
        </div>
        {!!t.overlap.length && (
          <div className="warn">
            <b>原账重叠　原始期间 / 行 / 借 / 贷 / 期末净额</b>
            {t.overlap.map((r, i) => (
              <div key={i}>{format(r)}</div>
            ))}
          </div>
        )}
      </div>
      {!!t.changes?.length && (
        <p className="warn">
          逐行比对（类别、期间、旧版减少、新版增加，修改按一减一增）　
          {t.changes.map(format).join(' / ')}
        </p>
      )}
      {!!t.cumulative.length && (
        <p>
          累计表有交叉，不能只补部分月份。{t.cumulative.map(format).join('，')}
        </p>
      )}
      <p>按整张凭证排除　{t.excluded.map(format).join('、') || '无'}</p>
      <div className="checks">
        {t.checks.map((r, i) => (
          <span className={r[2] === '相符' ? '' : 'warn'} key={i}>
            {format(r.slice(0, 5))}
          </span>
        ))}
      </div>
    </div>
  )
}
type Run = (fn: () => Promise<void>) => void
export function ImportPanel({
  initial,
  trial,
  run,
  finish,
  close,
}: {
  initial: Card[]
  trial?: Trial
  run: Run
  finish: (
    mode: string,
    auto?: boolean,
    rules?: Record<string, string>,
  ) => Promise<void>
  close: () => void
}) {
  const [cards, set] = useState(initial),
    [t, show] = useState(trial),
    [index, pick] = useState(0)
  const c = cards[index]
  const [auto, setAuto] = useState<boolean>()
  const [rules, setRules] = useState<Record<string, string>>({})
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
    run(() => finish(mode, auto, changes))
  }
  useEffect(() => {
    void call<boolean>('splitOption').then(setAuto)
  }, [])
  function edit(p: Partial<Card>) {
    show(undefined)
    set(cards.map((x, i) => (i === index ? { ...c, ...p, known: false } : x)))
  }
  const overlap = t && (t.overlap.length > 0 || t.cumulative.length > 0)
  return (
    <div className="dialog">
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
        <small>选择工作表核对列名和样例。留空的列仍随账套保存。</small>
        <div className="spacer" />
        <button onClick={close}>取消</button>
        {!t ? (
          <button
            className="primary"
            onClick={() =>
              run(async () => show(await call<Trial>('preview', { cards })))
            }
          >
            重新试算
          </button>
        ) : (
          <>
            {overlap && (
              <button onClick={() => submit('补新')}>只补新月份</button>
            )}
            <button className="primary" onClick={() => submit('更新')}>
              {overlap ? '更新重叠月份并补新' : '确认导入'}
            </button>
          </>
        )}
      </div>
      <div className="scroll">
        <div className="sheet-tabs">
          {cards.map((x, i) => (
            <button
              key={i}
              className={i === index ? 'active' : ''}
              onClick={() => pick(i)}
            >
              {i + 1}　{x.file} / {x.sheet} · {names[x.kind] || '跳过'} ·{' '}
              {x.format}
            </button>
          ))}
        </div>
        <div className="tools">
          <select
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
          <label>
            表头第{' '}
            <input
              type="number"
              min={1}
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
              value={c.depth}
              onChange={(e) => edit({ depth: +e.target.value })}
            />{' '}
            行
          </label>
          <button
            onClick={() =>
              run(async () =>
                edit(
                  await call<Card>('recognize', {
                    index,
                    header: c.header,
                    depth: c.depth,
                  }),
                ),
              )
            }
          >
            重新识别表头
          </button>
          <label>
            缺期间时{' '}
            <input
              placeholder="202612 或 2026-AA"
              value={c.period}
              onChange={(e) => edit({ period: e.target.value })}
            />
          </label>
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
                  placeholder="待核"
                  value={c.cover}
                  title="只填已含的调整期，例如 15、AA。不含调整填 12，不确定留空"
                  onChange={(e) => edit({ cover: e.target.value })}
                />
              </label>
              <small>不含填 12，已含填具体标识（如 15、AA），不确定留空。</small>
            </>
          )}
        </div>
        <div className="tools">
          <label>
            单位{' '}
            <input
              placeholder="按原表"
              value={c.org}
              onChange={(e) => edit({ org: e.target.value })}
            />
          </label>
          <label>
            账簿{' '}
            <input
              placeholder="按原表"
              value={c.book}
              onChange={(e) => edit({ book: e.target.value })}
            />
          </label>
          <small>
            {c.known ? '已复用模板' : '请核对原表各列的含义'}。自定义辅助列填“维度:类别名”。
          </small>
          <b className="warn">{!t && c.warning}</b>
        </div>
        <datalist id="fields">
          {fields.map((s) => (
            <option key={s}>{s}</option>
          ))}
        </datalist>
        <div className="mapping">
          {c.labels.map((s, i) => (
            <label key={i}>
              <b title={s}>{s}</b>
              <input
                list="fields"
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
                {!attention && '（本批未发现多维辅助核算，无需手动指定主维度）'}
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
                          <td>
                            {code}　{d.name}
                          </td>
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
          <Report t={t} />
        ) : (
          <p>
            请核对工作表、关键列、主体和期间。修改表头位置后请点“重新识别表头”，再重新试算。
          </p>
        )}
      </div>
    </div>
  )
}
export type History = {
  batches: string[][]
  templates: string[][]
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
  return (
    <div className="dialog">
      <div className="tools">
        <strong>导入结构映射</strong>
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
                <label key={k}>
                  {k}
                  <input
                    value={v}
                    onChange={(e) => change({ ...map, [k]: e.target.value })}
                  />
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
