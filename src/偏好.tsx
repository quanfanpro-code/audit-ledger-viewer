import { createContext, useContext, useLayoutEffect, useState } from 'react'
const lightThemes = ['经典蓝', '青绿', '暖白']
const options = {
  字体: ['Microsoft YaHei UI', '宋体', '等线'],
  字号: ['13', '14', '15', '16', '18'],
  主题: [...lightThemes, '深色'],
  金额单位: ['元', '万元', '百万元', '亿元'],
  小数位: ['自动', '0', '1', '2', '3', '4'],
  零值: ['数字', '横线', '空白'],
  负数: ['负号', '括号'],
  操作提示: ['开启', '关闭'],
}
type Key = keyof typeof options
type Preferences = Record<Key, string>
const keys = Object.keys(options) as Key[]
const defaults = Object.fromEntries(
  keys.map((k) => [k, options[k][0]]),
) as Preferences
export const Display = createContext(defaults)
export const useDisplay = () => useContext(Display)
export const units = options.金额单位
const scales = [1, 10000, 1000000, 100000000]
export function useSettings() {
  const [prefs, set] = useState(() => {
    const p = { ...defaults, 浅色主题: defaults.主题 }
    try {
      const saved = JSON.parse(localStorage.getItem('显示偏好') ?? '{}')
      for (const k of keys) if (options[k].includes(saved[k])) p[k] = saved[k]
      if (lightThemes.includes(saved.浅色主题)) p.浅色主题 = saved.浅色主题
    } catch {}
    return p
  })
  const [open, show] = useState(false)
  const [error, warn] = useState('')
  const dark = prefs.主题 === '深色'
  useLayoutEffect(() => {
    const root = document.documentElement
    root.dataset.theme = prefs.主题
    root.style.colorScheme = dark ? 'dark' : 'light'
  }, [prefs.主题, dark])
  function change(next: Preferences) {
    const light = dark ? prefs.浅色主题 : prefs.主题
    const updated = { ...next, 浅色主题: next.主题 === '深色' ? light : next.主题 }
    set(updated)
    try {
      localStorage.setItem('显示偏好', JSON.stringify(updated))
      warn('')
    } catch {
      warn('无法保存偏好，本次设置仅在当前窗口有效。')
    }
  }
  const themeButton = (
    <button
      className="theme-switch"
      onClick={() => change({ ...prefs, 主题: dark ? prefs.浅色主题 : '深色' })}
    >
      {dark ? '浅色模式' : '深色模式'}
    </button>
  )
  const dialog = open && (
    <div className="veil">
      <section
        className="dialog preferences"
        role="dialog"
        aria-label="显示偏好"
      >
        <h3>显示偏好</h3>
        <p>
          更改立即生效，仅影响本机显示。原账不变，月间分析按页面所选单位导出。拖动账簿列头右边缘可记住列宽。
        </p>
        {keys.map((k) => (
          <label key={k}>
            {k}
            <select
              aria-label={k}
              value={prefs[k]}
              onChange={(e) => change({ ...prefs, [k]: e.target.value })}
            >
              {options[k].map((v) => (
                <option key={v} value={v}>
                  {v === 'Microsoft YaHei UI' ? '微软雅黑' : v}
                </option>
              ))}
            </select>
          </label>
        ))}
        {error && <p role="status">{error}</p>}
        <button onClick={() => change(defaults)}>恢复显示默认值</button>{' '}
        <button className="primary" onClick={() => show(false)}>
          完成
        </button>
      </section>
    </div>
  )
  return { prefs, show, dialog, themeButton }
}
export function amountText(
  raw: string | number,
  p: Preferences,
  unit = p.金额单位,
) {
  if (raw === '') return ''
  const n = typeof raw === 'number' ? raw : Number(raw.replaceAll(',', ''))
  if (!Number.isFinite(n)) return String(raw)
  if (!n && p.零值 !== '数字') return p.零值 === '横线' ? '—' : ''
  const v = n / scales[units.indexOf(unit)]
  const digits = p.小数位 === '自动' ? null : Number(p.小数位)
  const text =
    digits === null && unit === '元' && typeof raw === 'string'
      ? raw
      : Math.abs(v).toLocaleString('zh-CN', {
          minimumFractionDigits: digits ?? 2,
          maximumFractionDigits: digits ?? 4,
        })
  if (n >= 0) return text
  return p.负数 === '括号'
    ? '(' + text.replace(/^-/, '') + ')'
    : '-' + text.replace(/^-/, '')
}
export const monetary =
  /金额|余额$|借方发生|贷方发生|借方合计|贷方合计|净发生额|结转净额|可转余额|增值税|^借方$|^贷方$/
