import { 搜索下拉框 } from '../components/搜索下拉框'
import { useEffect, useState } from 'react'
import { call } from '../Import'
import { writeTable } from '../ledger'
import './原表查阅.css'

type Data = { count: number; total: number; rows: [number, string[]][] }
export function OriginalSheet({
  initial,
  close,
}: {
  initial: { id?: number; line?: number }
  close: () => void
}) {
  const [list, setList] = useState<string[][]>([])
  const [id, setId] = useState(initial.id)
  const [search, setSearch] = useState('')
  const [offset, setOffset] = useState(Math.max(0, (initial.line || 1) - 1))
  const [data, setData] = useState<Data>()
  const [message, setMessage] = useState('')
  const [saving, setSaving] = useState(false)
  useEffect(() => {
    let active = true
    call<string[][]>('originalList')
      .then((items) => {
        if (!active) return
        setList(items)
        if (!items.length) setMessage('当前账套未保存原始工作表')
        else if (!initial.id) setId(Number(items[0][0]))
        else if (!items.some(([key]) => Number(key) === initial.id))
          setMessage('未找到这份原表，请选择其他工作表')
      })
      .catch((e) => active && setMessage(String(e)))
    return () => {
      active = false
    }
  }, [initial.id])
  useEffect(() => {
    if (!id) return
    let active = true
    setData(undefined)
    setMessage('')
    const timer = setTimeout(
      () =>
        call<Data>('originalRows', { id, search, offset })
          .then((d) => {
            if (active) setData(d)
          })
          .catch((e) => active && setMessage(String(e))),
      search ? 250 : 0,
    )
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [id, search, offset])
  async function save() {
    setSaving(true)
    try {
      const path = await call<string | null>('exportOriginal', { id })
      setMessage(path ? '已导出到 ' + path : '')
    } catch (e) {
      setMessage(String(e))
    } finally {
      setSaving(false)
    }
  }
  return (
    <div className="veil">
      <section
        className="dialog original-sheet"
        role="dialog"
        aria-label="原表查阅"
        onKeyDown={(e) => {
          if (e.key === 'Escape' && !saving) close()
        }}
      >
        <header>
          <h3>原表查阅</h3>
          <搜索下拉框
            aria-label="选择原表"
            disabled={saving}
            value={id ?? ''}
            onChange={(e) => {
              setId(+e.target.value)
              setOffset(0)
              setSearch('')
            }}
          >
            {list.map(([key, file, sheet, created]) => (
              <option key={key} value={key}>
                {file} / {sheet}　{created}　#{key}
              </option>
            ))}
          </搜索下拉框>
          <button disabled={saving} onClick={close}>
            关闭
          </button>
        </header>
        <div className="original-tools">
          <input
            type="search"
            placeholder="搜索原文"
            aria-label="搜索原文"
            value={search}
            onChange={(e) => {
              setSearch(e.target.value)
              setOffset(0)
            }}
          />
          <span>
            {data
              ? '共 ' +
                data.total +
                ' 行' +
                (search ? '，找到 ' + data.count + ' 行' : '')
              : message
                ? ''
                : '读取中'}
          </span>
          <button
            disabled={!offset}
            onClick={() => setOffset(Math.max(0, offset - 100))}
          >
            上一页
          </button>
          <span>
            {data?.rows.length
              ? [offset + 1, offset + data.rows.length].join(' 至 ')
              : ''}
          </span>
          <button
            disabled={!data || offset + 100 >= data.count}
            onClick={() => setOffset(offset + 100)}
          >
            下一页
          </button>
          <button
            disabled={!data?.rows.length}
            onClick={() =>
              data &&
              writeTable(data.rows.map(([, row]) => row))
                .then(() => setMessage('已复制本页原文'))
                .catch((e) => setMessage(String(e)))
            }
          >
            复制本页
          </button>
          <button
            className="primary"
            title="按保存的原文导出全部行，不套用搜索条件"
            disabled={!data || saving}
            onClick={save}
          >
            {saving ? '导出中' : '导出整表 XLSX'}
          </button>
        </div>
        {message && <div role="status">{message}</div>}
        <div className="original-grid" key={id + '-' + offset + search}>
          <table>
            <tbody>
              {data?.rows.map(([line, row]) => (
                <tr
                  key={line}
                  className={
                    initial.line === line && id === initial.id ? 'at-line' : ''
                  }
                >
                  <th>{line}</th>
                  {row.map((v, i) => (
                    <td key={i}>{v}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        <small>
          左侧为原行号。按导入时保存的单元格原文展示和导出，含未参与统计的行。
        </small>
      </section>
    </div>
  )
}
