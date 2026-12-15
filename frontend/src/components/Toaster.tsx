import { useEffect, useState } from 'react'

export interface ToastItem {
  id: number
  title: string
  body?: string
  kind?: 'ok' | 'err'
}

let seq = 0
const listeners = new Set<(t: ToastItem) => void>()

/** 从任意位置弹一条通知 */
export function toast(title: string, body?: string, kind: 'ok' | 'err' = 'ok') {
  const t: ToastItem = { id: ++seq, title, body, kind }
  listeners.forEach(fn => fn(t))
}

/** 右上角通知容器，挂在 App 根节点 */
export default function Toaster() {
  const [items, setItems] = useState<ToastItem[]>([])

  useEffect(() => {
    const fn = (t: ToastItem) => {
      setItems(x => [...x, t])
      window.setTimeout(() => setItems(x => x.filter(i => i.id !== t.id)), 5000)
    }
    listeners.add(fn)
    return () => { listeners.delete(fn) }
  }, [])

  if (!items.length) return null
  return (
    // 放底部中间：右上角有「下一根」，顶部还会被状态栏压住，弹窗挡在那里点不到
    <div className="fixed bottom-3 left-1/2 -translate-x-1/2 z-50 space-y-2 w-72 max-w-[85vw]">
      {items.map(t => (
        <div key={t.id}
             className={`card p-3 shadow-lg text-sm border ${t.kind === 'err' ? 'border-up/60' : 'border-down/60'}`}
             onClick={() => setItems(x => x.filter(i => i.id !== t.id))}>
          <div className="font-medium">{t.title}</div>
          {t.body && <div className="text-xs text-muted mt-0.5">{t.body}</div>}
        </div>
      ))}
    </div>
  )
}
