import { invoke } from '@tauri-apps/api/core'
export const columns = [
  '记账日期',
  '期间',
  '凭证字号',
  '摘要',
  '科目编码',
  '科目名称',
  '借方金额',
  '贷方金额',
  '客户',
  '部门',
]
export type Rect = [number, number, number, number]
export type Sort = [number, boolean][]
export type Query = {
  size: number
  year: number
  from: number
  to: number
  include: string
  exclude: string
  prefix: string
  sort: Sort
}
export type Summary = {
  count: number
  debit: number
  credit: number
  accounts: [string, string, number, number][]
  income: number[]
}
export type Result = [number, Summary, Summary]
export type Stats = {
  count: number
  numbers: number
  sum: number
  avg: number | null
  min: number | null
  max: number | null
  lines: number
}
export const empty = { include: '', exclude: '', prefix: '', sort: [] as Sort }
const fmt = new Intl.NumberFormat('zh-CN', {
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
})
export const money = (n?: number | null) =>
  n == null ? '—' : fmt.format(n / 100)
export function withHeaders(names: string[], rects: Rect[], text: string) {
  return (
    names
      .filter((_, j) => rects.some(([, b, , d]) => j >= b && j <= d))
      .map((name) => name.replace(/[\t\r\n]/g, ' '))
      .join('\t') +
    '\r\n' +
    text
  )
}

export function bounds(a: number, b: number, c: number, d: number): Rect {
  return [Math.min(a, c), Math.min(b, d), Math.max(a, c), Math.max(b, d)]
}

export async function copySelection(
  epoch: number,
  rects: Rect[],
  signal: AbortSignal,
  progress: (msg: string) => void,
  headers = false,
) {
  const { lines } = await invoke<Stats>('statistics', { epoch, rects })
  const parts: string[] = []
  for (let skip = 0; skip < lines; skip += 4096) {
    signal.throwIfAborted()
    progress(
      '复制中 ' +
        Math.floor((skip / lines) * 100) +
        '%' +
        (lines > 1048576
          ? '，超过 Excel 单表行数，可取消后分批选择或导出 TSV'
          : ''),
    )
    parts.push(
      await invoke<string>('copy_chunk', { epoch, rects, skip, limit: 4096 }),
    )
  }
  signal.throwIfAborted()
  const text = parts.join('').slice(0, -2)
  await writeTable(headers ? withHeaders(columns, rects, text) : text)
  progress(
    '已复制 ' +
      lines.toLocaleString() +
      ' 行' +
      (lines > 1048576 ? '，超过 Excel 单表行数' : ''),
  )
}

export async function writeTable(data: string | string[][]) {
  const text =
    typeof data === 'string'
      ? data
      : data
          .map((row) => row.map((v) => v.replace(/[\r\n\t]/g, ' ')).join('\t'))
          .join('\r\n')
  const formula = (v: string) =>
    /^\s*[=+@＝＋－＠-]/.test(v) && !/^-?\d+(\.\d+)?%?$/.test(v)
  const html =
    '<table>' +
    text
      .split('\r\n')
      .map(
        (line) =>
          '<tr>' +
          line
            .split('\t')
            .map((value) => {
              const protect =
                formula(value) ||
                /^0\d|^\d{16,}$/.test(value) ||
                (/^-?\d+(\.\d+)?$/.test(value) &&
                  value.replace(/[-.]/g, '').replace(/^0+|0+$/g, '').length >
                    15)
              const style = protect ? ' style="mso-number-format:\'\\@\'"' : ''
              return (
                '<td' +
                style +
                '>' +
                value
                  .replaceAll('&', '&amp;')
                  .replaceAll('<', '&lt;')
                  .replaceAll('>', '&gt;') +
                '</td>'
              )
            })
            .join('') +
          '</tr>',
      )
      .join('') +
    '</table>'
  await navigator.clipboard.write([
    new ClipboardItem({
      'text/html': new Blob([html], { type: 'text/html' }),
      'text/plain': new Blob(
        [text.replace(/[^\r\n\t]+/g, (v) => (formula(v) ? "'" + v : v))],
        { type: 'text/plain' },
      ),
    }),
  ])
}
