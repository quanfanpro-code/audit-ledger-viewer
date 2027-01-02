import { 搜索下拉框 } from './components/搜索下拉框'
import { createContext, useContext, useLayoutEffect, useState } from 'react'
import { amount, units } from './format'
export { units }
const lightThemes = ['经典蓝', '青绿', '暖白']
const options = {
  字体: ['Microsoft YaHei UI', '宋体', '等线'],
  数字字体: ['Microsoft YaHei UI', 'Times New Roman'],
  行高密度: ['标准', '紧凑', '舒适'],
  负数红字: ['开启', '关闭'],
  字号: ['13', '14', '15', '16', '18'],
  主题: [...lightThemes, '深色'],
  金额单位: units,
  小数位: ['2', '自动', '0', '1', '3', '4'],
  零值: ['横线', '数字', '空白'],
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
export const density: Record<string, number> = { 紧凑: 26, 标准: 30, 舒适: 34 }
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
    const roman = prefs.数字字体 === 'Times New Roman'
    root.style.setProperty(
      '--font-num',
      (roman ? "'Times New Roman', " : '') +
        "'Microsoft YaHei UI', 'Segoe UI', sans-serif",
    )
    root.style.setProperty('--num-extra', roman ? '2px' : '0px')
    root.style.setProperty('--size-base', prefs.字号 + 'px')
    root.style.setProperty('--rh', density[prefs.行高密度] + 'px')
    root.style.colorScheme = dark ? 'dark' : 'light'
  }, [prefs, dark])
  useLayoutEffect(() => {
    if (!open) return
    const escape = (e: KeyboardEvent) => {
      if (e.key === 'Escape') show(false)
    }
    window.addEventListener('keydown', escape)
    return () => window.removeEventListener('keydown', escape)
  }, [open])
  function change(next: Preferences) {
    const light = dark ? prefs.浅色主题 : prefs.主题
    const updated = {
      ...next,
      浅色主题: next.主题 === '深色' ? light : next.主题,
    }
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
            <搜索下拉框
              aria-label={k}
              value={prefs[k]}
              onChange={(e) => change({ ...prefs, [k]: e.target.value })}
            >
              {options[k].map((v) => (
                <option key={v} value={v}>
                  {v === 'Microsoft YaHei UI'
                    ? '微软雅黑'
                    : v === 'Times New Roman'
                      ? 'Times New Roman（新罗马）'
                      : v}
                </option>
              ))}
            </搜索下拉框>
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
  return amount(raw, { ...p, 金额单位: unit }).text
}
export const monetary =
  /金额|余额$|借方发生|贷方发生|借方合计|贷方合计|净发生额|结转净额|可转余额|增值税|^借方$|^贷方$/
