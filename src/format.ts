import { createContext, useContext } from 'react'
// 前端展开、趋势取数与后端 is_child_code 使用相同的层级边界。
export function isChildCode(parent: string, code: string): boolean {
  if (!parent || code === parent || !code.startsWith(parent)) return false
  if (/[.-]/.test(code)) {
    const parts = code.split(/[.-]/)
    return parts.every(Boolean) &&
      (/[.-]/.test(code[parent.length]) || isChildCode(parent, parts[0]))
  }
  return parent.length >= 3 && (code.length - parent.length) % 2 === 0 && /^[0-9]+$/.test(code)
}

type AccountName = { code: string; name: string }
type AccountPath = {
  name: string
  rootName: string
  fullPath: string
  rootCode: string
}
type Hierarchy = Map<string, AccountPath>
function prefixed(name: string, root: string) {
  return (
    name === root ||
    (name.startsWith(root) && /^\s*[/·-]/.test(name.slice(root.length)))
  )
}
function fullPath(parent: AccountPath | undefined, name: string) {
  return !parent || prefixed(name, parent.rootName) || parent.fullPath === name
    ? name
    : parent.fullPath + ' / ' + name
}
// 只枚举已有的合法前缀，不按四位截断，也不对科目表做两两比较。
function parentCode(code: string, hierarchy: Hierarchy) {
  for (let i = code.length - 1; i > 0; i--) {
    const parent = code.slice(0, i)
    if (hierarchy.has(parent) && isChildCode(parent, code)) return parent
  }
}
export function buildAccountHierarchy(accounts: AccountName[]): Hierarchy {
  const hierarchy: Hierarchy = new Map()
  for (const { code, name } of [...accounts].sort(
    (a, b) => a.code.length - b.code.length,
  )) {
    if (!code || !name) continue
    const parent = hierarchy.get(parentCode(code, hierarchy) ?? '')
    const rootName = parent?.rootName ?? name
    hierarchy.set(code, {
      name,
      rootName,
      rootCode: parent?.rootCode ?? code,
      fullPath: fullPath(parent, name),
    })
  }
  return hierarchy
}
export function formatAccountName(
  code: string,
  name: string,
  hierarchy: Hierarchy,
) {
  if (!code || !name) return name
  const item =
    hierarchy.get(code) ?? hierarchy.get(parentCode(code, hierarchy) ?? '')
  return !item || item.rootCode === code || prefixed(name, item.rootName)
    ? name
    : item.rootName + ' / ' + name
}
export function formatAccountLabel(
  code: string,
  name: string,
  hierarchy: Hierarchy,
) {
  return [code, formatAccountName(code, name, hierarchy)]
    .filter(Boolean)
    .join(' ')
}
export function accountDisplay(h: Hierarchy) {
  const raw = (code: string) => h.get(code)?.name ?? ''
  return {
    raw,
    rootInfo(code: string) {
      const item = h.get(code) ?? h.get(parentCode(code, h) ?? '')
      if (item) return { code: item.rootCode, name: item.rootName }
      const root = code.split(/[.-]/, 1)[0]
      const key =
        root === code && /^\d{6,}$/.test(code) ? code.slice(0, 4) : root || code
      return { code: key, name: raw(key) }
    },
    root: (code: string) => {
      const item = h.get(code) ?? h.get(parentCode(code, h) ?? '')
      return item?.rootCode !== code ? item?.rootName : undefined
    },
    name: (code: string, name = raw(code)) => formatAccountName(code, name, h),
    label: (code: string, name = raw(code)) =>
      formatAccountLabel(code, name, h),
    path: (code: string, name = raw(code)) =>
      name === raw(code)
        ? h.get(code)?.fullPath ?? name
        : fullPath(h.get(parentCode(code, h) ?? ''), name),
  }
}
export const AccountContext = createContext(accountDisplay(new Map()))
export const useAccounts = () => useContext(AccountContext)

type Options = Partial<
  Record<'金额单位' | '小数位' | '负数' | '零值' | '负数红字', string>
>
const unitShifts: Record<string, number> = {
  元: 0,
  万元: 4,
  百万元: 6,
  亿元: 8,
}
export const units = Object.keys(unitShifts)
type Value = string | number | null | undefined

// 原账字符串直接按十进制移位，避免大额四位小数先转为浮点数丢精度。
function decimal(raw: string | number, places: number, shift = 0) {
  const value = String(raw).replaceAll(',', '').trim()
  const match = /^([+-]?)(\d*)(?:\.(\d*))?(?:e([+-]?\d+))?$/i.exec(value)
  if (
    !match ||
    !(match[2] || match[3]) ||
    Math.abs(Number(match[4] || 0)) > 308
  )
    return
  const digits = match[2] + (match[3] || '')
  const end = match[2].length + places + Number(match[4] || 0) - shift
  const tail = digits.slice(Math.max(0, end))
  const rounded =
    BigInt(digits.slice(0, Math.max(0, end)).padEnd(end, '0') || 0) +
    (end >= 0 && tail[0] >= '5' ? 1n : 0n)
  const s = String(rounded).padStart(places + 1, '0')
  const zero = !/[1-9]/.test(digits)
  return {
    zero,
    roundedToZero: !zero && rounded === 0n,
    negative: match[1] === '-' && !zero,
    whole: s.slice(0, s.length - places),
    fraction: s.slice(s.length - places),
    tail: /[1-9]/.test(tail),
  }
}
export function amount(raw: Value, p: Options = {}, normalCredit = false) {
  if (raw == null) return { text: '未提供', title: '未提供', red: false }
  if (raw === '') return { text: '', title: '无发生', red: false }
  const automatic = p.小数位 === '自动'
  const v = decimal(
    raw,
    automatic ? 4 : Number(p.小数位 ?? 2),
    unitShifts[p.金额单位 ?? '元'] ?? 0,
  )
  if (!v)
    return {
      text: typeof raw === 'string' ? raw : '',
      title: '无法计算',
      red: false,
    }
  const title =
    String(raw) +
    ' 元' +
    (v.roundedToZero ? '（非零小额，按当前单位舍入）' : '')
  if (v.zero && p.零值 !== '数字')
    return { text: p.零值 === '空白' ? '' : '—', title, red: false }
  const frac = automatic
    ? v.fraction.replace(/0+$/, '').padEnd(2, '0')
    : v.fraction
  const number =
    v.whole.replace(/\B(?=(\d{3})+(?!\d))/g, ',') + (frac ? '.' + frac : '')
  return {
    text: !v.negative
      ? number
      : p.负数 === '括号'
        ? '(' + number + ')'
        : '-' + number,
    title,
    red: v.negative && !normalCredit && p.负数红字 !== '关闭',
  }
}
export const twoDecimals = new Intl.NumberFormat('zh-CN', {
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
}).format
export const countText = new Intl.NumberFormat('zh-CN').format
export const auditAmount = (v: Value) =>
  amount(v, {
    小数位: /\.\d{2}\d*[1-9]/.test(String(v)) ? '4' : '2',
    零值: '数字',
  }).text
export function periodText(raw: string) {
  return raw.replace(
    /^(\d{4})(0[1-9]|1[0-2])$/,
    (_, year, month) => year + '年' + Number(month) + '月',
  )
}
export function voucherText(key: string) {
  if (!key.startsWith('[')) return key
  try {
    const [period, word, no] = JSON.parse(key)
    return [
      periodText(String(period)),
      [word, no].filter(Boolean).join('-'),
    ].join(' ')
  } catch {
    return '凭证号待核对'
  }
}
export function checkText(text: string) {
  return text
    .replace(/\d+(?= 行)/g, (n) => countText(+n))
    .replace(
      /(差额|借差|贷差|借贷不平|金额变化|新增|消失|同编码名称变化) (-?\d+\.\d{2,4})(?!\d)/g,
      (_, label, n) => label + ' ' + auditAmount(n),
    )
}
const ratio = new Intl.NumberFormat('zh-CN', {
  style: 'percent',
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
})
export const percent = (n: number) =>
  Number.isFinite(n) ? ratio.format(n) : ''
export const points = (n: number) =>
  Number.isFinite(n)
    ? (n > 0 ? '+' : '') + percent(n).replace('%', ' 个百分点')
    : ''
export function uppercase(raw: number | string) {
  const value = decimal(raw, 2)
  if (!value || value.whole.length > 16)
    throw RangeError('人民币金额无效或超出范围')
  const { whole, fraction, negative, tail } = value
  const digits = '零壹贰叁肆伍陆柒捌玖'
  let text = '',
    zero = false
  for (let i = 0; i < whole.length; i++) {
    const n = +whole[i],
      power = whole.length - i - 1
    if (n) {
      text += (zero ? '零' : '') + digits[n] + ['', '拾', '佰', '仟'][power % 4]
      zero = false
    } else zero = !!text
    if (power && power % 4 === 0 && +whole.slice(Math.max(0, i - 3), i + 1))
      text += ['', '万', '亿', '万亿'][power / 4]
  }
  const [j, f] = fraction.split('').map(Number)
  const note = [negative ? '红字' : '', tail ? '分以下尾差，四舍五入至分' : '']
    .filter(Boolean)
    .join('，')
  return (
    (negative && (text || j || f) ? '负' : '') +
    (text || '零') +
    '元' +
    (j || f
      ? (j ? digits[j] + '角' : '零') + (f ? digits[f] + '分' : '')
      : '整') +
    (note ? '（' + note + '）' : '')
  )
}
