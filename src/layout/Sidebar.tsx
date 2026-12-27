import { useState } from 'react'
import { types } from '../Finance'
export const pages: Record<string, string> = {
  余额: '科目余额表',
  序时账: '序时账',
  明细: '科目明细账',
  辅助余额: '辅助账',
  辅助明细: '辅助明细账',
  凭证: '凭证查阅',
  体检: '勾稽体检',
  分录清单: '已勾选清单',
  凭证清单: '凭证清单',
  月间分析: '月度分析',
  科目映射: '映射与规则中心',
}
export function Sidebar({
  small,
  fold,
  current,
  open,
  checks,
  pending,
  ready,
  importBook,
  settings,
  profit,
}: {
  small: boolean
  fold: () => void
  current: string
  open: (name: string, newTab?: boolean) => void
  checks: number
  pending: number
  ready: boolean
  importBook?: () => void
  settings: () => void
  profit: string
}) {
  const [reports, toggleReports] = useState(false),
    [metrics, toggleMetrics] = useState(false)
  const [menu, show] = useState<{ name: string; x: number; y: number }>()
  function entry(
    name: string,
    path: string,
    action?: () => void,
    expanded?: boolean,
    count = 0,
  ) {
    const title = pages[name] ?? name
    return (
      <button
        key={name}
        aria-label={title}
        title={title}
        aria-expanded={expanded}
        disabled={!action && !ready}
        className={
          (current === name ? 'current ' : '') + (!path ? 'child' : '')
        }
        onContextMenu={(e) => {
          if (!action) {
            e.preventDefault()
            show({
              name,
              x: e.clientX,
              y: Math.min(e.clientY, innerHeight - 50),
            })
          }
        }}
        onClick={action ?? (() => open(name))}
      >
        {path ? (
          <svg
            width="16"
            height="16"
            viewBox="0 0 20 20"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinejoin="round"
          >
            <path d={path} />
          </svg>
        ) : small ? (
          title.slice(0, 2)
        ) : null}
        {!small && title}
        {expanded !== undefined && !small && <b>{expanded ? '−' : '＋'}</b>}
        {count > 0 && <i>{count.toLocaleString('zh-CN')}</i>}
      </button>
    )
  }
  return (
    <aside className={small ? 'small' : ''}>
      <nav>
        {importBook && (
          <button className="import" onClick={importBook}>
            导入账簿
          </button>
        )}
        <div className="group">账簿与凭证</div>
        {entry('余额', 'M2 3H18V17H2Z M2 8H18M8 8V17')}
        {entry('序时账', 'M3 3H17V17H3Z M6 7H14M6 10H14M6 13H14')}
        {entry('明细', 'M2 4H8L10 6L12 4H18V16H12L10 18L8 16H2Z M10 6V18')}
        {entry('辅助余额', 'M3 2H11V10H3Z M8 10V17H17V8H11')}
        {entry('凭证', 'M2 4H18V16H2Z M5 8H15M5 12H10')}
        <div className="group">报表与分析</div>
        {entry(
          '财务报表',
          'M4 2H12L16 6V18H4Z M7 9H13M7 13H13',
          () => toggleReports(!reports),
          reports,
        )}
        {reports && ['资产负债表', profit].map((n) => entry(n, ''))}
        {entry(
          '财务分析',
          'M2 2V17H18M5 14V10M10 14V5M15 14V8',
          () => toggleMetrics(!metrics),
          metrics,
        )}
        {metrics && types.map((n) => entry(n, ''))}
        {entry('月间分析', 'M2 5H18V17H2Z M2 9H18M6 2V7M14 2V7')}
        <div className="group">审计复核与底稿</div>
        {entry('往来重分类', 'M2 6H17L13 2M18 14H3L7 18')}
        {entry(
          '对方科目分析',
          'M2 2H8V8H2Z M12 12H18V18H12Z M5 8V15H12M8 5H15V12',
        )}
        {entry(
          '体检',
          'M1 10H6L9 3L12 17L15 10H19',
          undefined,
          undefined,
          checks,
        )}
        {entry('分录清单', 'M17 10V17H3V3H13 M6 9L10 13L18 4')}
        <div className="group">映射与规则中心</div>
        {entry(
          '科目映射',
          'M2 4H8V10H2Z M12 10H18V16H12Z M8 7H15V10',
          undefined,
          undefined,
          pending,
        )}
        {entry('显示偏好', 'M2 6H18M2 14H18M6 3V9M14 11V17', settings)}
        <button
          className="fold"
          onClick={fold}
          aria-label={small ? '展开侧栏' : '收起侧栏'}
        >
          {small ? '»' : '«　收起侧栏'}
        </button>
      </nav>
      {menu && (
        <div
          className="dismiss"
          onClick={() => show(undefined)}
          onKeyDown={(e) => {
            if (e.key === 'Escape') show(undefined)
          }}
        >
          <div className="popup" style={{ top: menu.y, left: menu.x }}>
            <button autoFocus onClick={() => open(menu.name, true)}>
              在新页签打开
            </button>
          </div>
        </div>
      )}
    </aside>
  )
}
