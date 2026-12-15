import { useCallback, useEffect, useRef, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { api, dlog, type SaveDetail } from '../lib/api'
import { cacheGet, cacheSet } from '../lib/cache'

export const money = (v: number) =>
  v.toLocaleString('zh-CN', { minimumFractionDigits: 2, maximumFractionDigits: 2 })

export const pct = (v: number) => (v >= 0 ? '+' : '') + v.toFixed(2) + '%'
export const cls = (v: number) => (v > 0 ? 'text-up' : v < 0 ? 'text-down' : 'text-slate-300')
export const price2 = (v: number) => v.toFixed(2)

export type Tab = 'trade' | 'watch' | 'market' | 'holdings' | 'report'

interface ShellProps {
  saveId: number
  detail: SaveDetail | null
  tab: Tab
  onAdvance?: () => void
  advancing?: boolean
  /** 变 true 时自动播放停下（比如本局走完了） */
  stopPlay?: boolean
  children: React.ReactNode
  right?: React.ReactNode
}

/** 全局外壳：窄状态栏 + 主导航 + 内容区，手机/桌面都适配 */
export function Shell({ saveId, detail, tab, onAdvance, advancing, stopPlay, children, right }: ShellProps) {
  const nav = useNavigate()
  const acct = detail?.account
  const preopen = detail?.preopen
  const [playing, setPlaying] = useState(false)
  const [speed, setSpeed] = useState(1.0)
  const timer = useRef<number | null>(null)
  const advanceRef = useRef(onAdvance)
  advanceRef.current = onAdvance
  useEffect(() => { if (stopPlay) setPlaying(false) }, [stopPlay])

  // 自动播放：等这一根真正跑完（含刷新）再排下一根。
  // 原来 setInterval 不等结果就发下一次，请求一层层积压，
  // 停下之后队列还在慢慢放，看起来就是「暂停了还在跑」。
  useEffect(() => {
    if (timer.current) { clearTimeout(timer.current); timer.current = null }
    dlog(`shell autoplay effect playing=${playing} speed=${speed}`)
    if (!playing) return
    let alive = true
    const loop = async () => {
      if (!alive) { dlog('shell autoplay loop: not alive'); return }
      try { await advanceRef.current?.() } catch (e: any) { dlog(`shell autoplay advance threw: ${e?.message || e}`) }
      if (!alive) { dlog('shell autoplay loop: became not alive'); return }
      timer.current = window.setTimeout(loop, speed * 1000)
    }
    timer.current = window.setTimeout(loop, speed * 1000)
    return () => {
      alive = false
      dlog(`shell autoplay cleanup playing=${playing} speed=${speed}`)
      if (timer.current) { clearTimeout(timer.current); timer.current = null }
    }
  }, [playing, speed])

  const tabs: [Tab, string][] = [
    ['trade', '交易'],
    ['watch', '自选'],
    ['market', '大盘'],
    ['holdings', '持仓'],
    ['report', '报告'],
  ]

  return (
    <div className="h-full flex flex-col bg-bg text-slate-200 overflow-hidden">
      <header className="shrink-0 border-b border-line bg-panel/70">
        {/* 第一行：名称 + 净值 + 推进控制 */}
        <div className="flex items-center gap-1.5 px-2 h-9 text-xs min-w-0">
          <button className="btn-ghost !px-1.5 !py-1 text-xs shrink-0" onClick={() => nav('/')}>存档</button>
          <span className="font-medium truncate max-w-[5.5em] shrink-0">{detail?.save.name ?? '…'}</span>
          {acct && (
            <span className="num text-muted hidden sm:inline shrink-0">
              {acct.date} · {preopen ? '未开盘' : `tick ${detail?.ticks ?? 0}/48`}
            </span>
          )}
          <span className="flex-1 min-w-1" />
          {acct && (
            <span className="num shrink-0 whitespace-nowrap">
              <span className="text-muted mr-1 hidden xs:inline">净值</span>
              <span className="text-slate-100">{money(acct.nav)}</span>
              <span className={`ml-1 ${cls(acct.pnl_pct)}`}>{pct(acct.pnl_pct)}</span>
            </span>
          )}
          {acct && (
            <span className="num shrink-0 whitespace-nowrap hidden xs:inline">
              <span className="text-muted mr-1">今日</span>
              <span className={cls(acct.today_pnl ?? 0)}>
                {(acct.today_pnl ?? 0) >= 0 ? '+' : ''}{money(acct.today_pnl ?? 0)}
              </span>
              <span className={`ml-0.5 ${cls(acct.today_pnl ?? 0)}`}>{pct(acct.today_pnl_pct ?? 0)}</span>
            </span>
          )}
          {acct && (
            <span className="num shrink-0 whitespace-nowrap hidden sm:inline">
              <span className="text-muted mr-1">本月</span>
              <span className={cls(acct.month_pnl ?? 0)}>
                {(acct.month_pnl ?? 0) >= 0 ? '+' : ''}{money(acct.month_pnl ?? 0)}
              </span>
              <span className={`ml-0.5 ${cls(acct.month_pnl ?? 0)}`}>{pct(acct.month_pnl_pct ?? 0)}</span>
            </span>
          )}
          {onAdvance && (
            <>
              {/* 不设 disabled：飞行期间的点击交给 doAdvance 排队，
                  禁用会把连点全吃掉，手感被一次往返锁死 */}
              <button className={`btn-primary !px-2 !py-1 text-xs shrink-0 whitespace-nowrap ${advancing ? 'opacity-60' : ''}`}
                      onClick={() => onAdvance()}>
                下一根
              </button>
              <button
                className={`!px-2 !py-1 rounded-lg text-xs shrink-0 transition-colors ${playing
                  ? 'bg-accent text-white' : 'bg-line/60 text-slate-200 hover:bg-line'}`}
                onClick={() => { dlog(`shell play btn clicked playing=${playing}`); setPlaying(p => !p) }}
                title={playing ? '暂停' : '自动播放'}>
                {playing ? '⏸ 暂停' : '▶ 播放'}
              </button>
              <input type="range" min={0.2} max={5} step={0.2} value={speed}
                     onChange={e => setSpeed(Number(e.target.value))}
                     className="w-14 sm:w-16 accent-[#4d8dff] shrink-0" />
              <span className="num text-muted w-7 shrink-0 text-[10px]">{speed.toFixed(1)}s</span>
            </>
          )}
          {right}
        </div>
        {/* 第二行：主导航 */}
        <nav className="flex items-center gap-1 px-2 pb-1 overflow-x-auto">
          {tabs.map(([k, label]) => (
            <button key={k}
                    onClick={() => nav(`/${k === 'trade' ? 'trade' : k}/${saveId}`)}
                    className={`shrink-0 px-2.5 py-1 rounded-md text-xs ${tab === k ? 'bg-line text-white' : 'text-muted hover:text-slate-200'}`}>
              {label}
            </button>
          ))}
        </nav>
      </header>
      <main className="flex-1 min-h-0 overflow-hidden">{children}</main>
    </div>
  )
}

/** 统一加载 save 详情的小 hook */
export function useSaveDetail(saveId: number) {
  // 先用缓存渲染（切页回来不闪），再后台刷新
  const [detail, setDetail] = useState<SaveDetail | null>(
    () => cacheGet<SaveDetail>(`detail:${saveId}`) ?? null)
  const [err, setErr] = useState('')
  const refresh = useCallback(async () => {
    try {
      const d = await api.saveDetail(saveId)
      setDetail(d)
      cacheSet(`detail:${saveId}`, d)
      return d
    } catch (e: any) { setErr(e.message); return null }
  }, [saveId])
  useEffect(() => { refresh() }, [refresh])
  return { detail, err, setErr, refresh, setDetail }
}

/** 小标签 */
export function Tag({ children, tone = 'muted' }: { children: React.ReactNode; tone?: 'muted' | 'up' | 'down' | 'accent' }) {
  const map = { muted: 'bg-line/70 text-muted', up: 'bg-up/15 text-up', down: 'bg-down/15 text-down', accent: 'bg-accent/20 text-accent' }
  return <span className={`px-1.5 py-0.5 rounded text-[10px] ${map[tone]}`}>{children}</span>
}
