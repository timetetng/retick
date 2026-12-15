import { useEffect, useMemo, useState } from 'react'
import { Avatar } from '../components/Avatar'
import { useNavigate, useParams } from 'react-router-dom'
import { api, type GameResult, type TradeMark } from '../lib/api'
import { cls, money, pct } from '../components/Shell'
import { PvpNavChart } from '../components/PvpNavChart'
import { PriceReplayChart } from '../components/PriceReplayChart'

interface ReplayPlayer {
  user_id: number; username: string; nickname?: string; avatar?: string; me: boolean; rank: number
  nav: number; pnl: number; pnl_pct: number; trade_count: number; win_rate: number
  days?: number; annual_pct?: number
  series: { ts: string; nav: number }[]
  markers: { ts: string; side: 'buy' | 'sell'; price: number; qty: number; eff_price: number }[]
}
interface Closed { code: string; name: string; username: string; buy_ts: string; sell_ts: string; buy_price: number; sell_price: number; qty: number; pnl: number; pnl_pct: number }

const PCOLORS = ['#4d8dff', '#ff4d4f', '#f0b429', '#c86bfa', '#00c48c']

export default function GameResultPage() {
  const { id } = useParams()
  const gid = Number(id)
  const navi = useNavigate()
  const [r, setR] = useState<GameResult | null>(null)
  const [rep, setRep] = useState<any | null>(null)
  // 5 分钟收盘价曲线（截到最后一笔成交），不用日线——按天看不出买卖价差
  const [px, setPx] = useState<{ ts: string; close: number }[]>([])
  const [err, setErr] = useState('')
  const [view, setView] = useState<'rank' | 'chart' | 'k'>('rank')
  // 买卖点一次只看一个人：选项卡切换（之前全部叠在一起，根本看不清）
  const [sel, setSel] = useState<number | 'all'>('all')

  useEffect(() => {
    api.gameResult(gid).then(setR).catch((e: any) => setErr(e.message))
    api.replay(gid).then(setRep).catch((e: any) => console.error('[replay]', e?.message))
  }, [gid])

  useEffect(() => {
    api.gamePrice5m(gid).then((x) => setPx(x.bars || [])).catch(() => setPx([]))
  }, [gid])

  // 回放数据还没回来 / 接口失败时，页面不能崩：统一兜一个完整结构。
  // 之前 rep 为 null 时直接读 rep.best 会抛 TypeError，React 整棵树卸载 → 黑屏。
  const safe = useMemo(() => ({
    players: (rep?.players || []) as ReplayPlayer[],
    bench: (rep?.bench || []) as { date: string; value: number }[],
    best: (rep?.best || []) as Closed[],
    worst: (rep?.worst || []) as Closed[],
    symbol: (rep?.symbol || { code: r?.game?.code || '', name: '' }) as { code: string; name: string },
  }), [rep, r])

  const players = safe.players
  const marks: TradeMark[] = useMemo(() => {
    const out: TradeMark[] = []
    if (sel === 'all') return out   // 「全部」状态不画点：多人混在一起必然糊成一团
    players.forEach((p, pi) => {
      if (sel !== p.user_id) return
      const color = PCOLORS[pi % PCOLORS.length]
      for (const m of p.markers || []) {
        out.push({
          ts: m.ts, code: safe.symbol?.code || '', name: p.username, side: m.side,
          price: m.price, qty: m.qty, fee: 0, eff_price: m.eff_price,
          owner_color: color, owner_label: '', owner_id: p.user_id,
        } as TradeMark)
      }
    })
    return out.sort((a, b) => (a.ts || '').localeCompare(b.ts || ''))
  }, [players, safe.symbol, sel])

  // 切换玩家时，默认把图表缩放到他第一笔交易附近，方便一眼看到操作
  const selPlayer = sel === 'all' ? null : players.find(p => p.user_id === sel) || null

  if (!r) return <div className="max-w-3xl mx-auto p-4 text-xs text-muted">{err || '加载中…'}</div>

  const board = r.board || []
  const top = board[0]
  const me = board.find(b => b.me)

  return (
    <div className="max-w-3xl mx-auto p-3 sm:p-4 space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <div className="text-xl font-bold whitespace-nowrap">结算</div>
          <div className="text-xs text-muted">
            {r.game?.name} · {safe.symbol?.name || r.game?.code} {r.game?.code} · {r.game?.start_date} ~ {r.game?.end_date}
          </div>
        </div>
        <button className="btn-ghost" onClick={() => navi('/games')}>返回列表</button>
      </div>

      {me && (
        <div className={`card p-4 ${me.rank === 1 ? 'border-[#f0b429]' : ''}`}>
          <div className="flex items-baseline justify-between">
            <div>
              <div className="text-xs text-muted">我的名次</div>
              <div className="text-2xl font-bold">
                第 {me.rank} 名{me.rank === 1 && <span className="text-[#f0b429] ml-1">🏆</span>}
              </div>
            </div>
            <div className="text-right">
              <div className={`text-xl num font-semibold ${cls(me.pnl)}`}>{pct(me.pnl_pct)}</div>
              <div className="text-xs num text-muted">总资产 {money(me.nav)}</div>
              <div className="text-xs num mt-0.5">
                <span className="text-muted">年化 </span>
                <span className={cls(me.annual_pct ?? 0)}>{pct(me.annual_pct ?? 0)}</span>
                <span className="text-muted"> · {me.days ?? 0} 个交易日</span>
              </div>
            </div>
          </div>
        </div>
      )}

      {players.length > 0 && (
        <div className="flex gap-1">
          {([['rank', '排行'], ['chart', '净值回放'], ['k', '买卖点']] as const).map(([k, label]) => (
            <button key={k} onClick={() => setView(k)}
                    className={`px-3 py-1.5 rounded text-xs ${view === k ? 'bg-accent text-white' : 'bg-line/60 text-muted'}`}>
              {label}
            </button>
          ))}
        </div>
      )}

      {view === 'rank' && (
        <>
          <div className="space-y-2">
            {board.map((b, i) => (
              <div key={b.user_id} className={`card p-3 flex items-center gap-3 ${b.me ? 'border-accent/60' : ''}`}>
                <div className={`w-8 h-8 rounded-full flex items-center justify-center text-sm font-bold shrink-0 ${
                  b.rank === 1 ? 'bg-[#f0b429] text-black' : b.rank === 2 ? 'bg-slate-400 text-black'
                    : b.rank === 3 ? 'bg-[#b87333] text-white' : 'bg-line text-muted'}`}>
                  {b.rank}
                </div>
                <Avatar avatar={(b as any).avatar} name={b.username} size={26}
                        color={PCOLORS[i % PCOLORS.length]} />
                <div className="min-w-0 flex-1">
                  <div className="flex items-baseline gap-2">
                    <span className="truncate" style={{ color: PCOLORS[i % PCOLORS.length] }}>{(b as any).nickname || b.username}</span>
                    {b.me && <span className="text-[10px] text-accent">你</span>}
                    {b.user_id === top?.user_id && board.length > 1 && <span className="text-[10px] text-[#f0b429]">第一</span>}
                  </div>
                  <div className="text-[11px] num text-muted">
                    总资产 {money(b.nav)}
                    {(() => {
                      const p = players.find(x => x.user_id === b.user_id)
                      return p ? ` · ${p.trade_count} 笔 · 胜率 ${p.win_rate}%` : ''
                    })()}
                  </div>
                </div>
                <div className="text-right shrink-0">
                  <div className={`num text-sm ${cls(b.pnl)}`}>{pct(b.pnl_pct)}</div>
                  <div className="num text-[11px]">
                    <span className="text-muted">年化 </span>
                    <span className={cls(b.annual_pct ?? 0)}>{pct(b.annual_pct ?? 0)}</span>
                  </div>
                  <div className={`num text-[11px] ${cls(b.pnl)}`}>{b.pnl >= 0 ? '+' : ''}{money(b.pnl)}</div>
                </div>
              </div>
            ))}
            {!board.length && <div className="card p-4 text-center text-xs text-muted">没有结算数据</div>}
          </div>

          {safe.best.length > 0 && (
            <div className="card p-3 space-y-1.5">
              <div className="text-xs font-medium text-up">赚得最多的交易</div>
              {safe.best.map((c, i) => <TradeLine key={i} c={c} good />)}
            </div>
          )}
          {safe.worst.length > 0 && (
            <div className="card p-3 space-y-1.5">
              <div className="text-xs font-medium text-down">亏得最惨的交易</div>
              {safe.worst.map((c, i) => <TradeLine key={i} c={c} />)}
            </div>
          )}

          <div className="text-[11px] text-muted text-center pt-1">
            结算已按各人当时 tick 强制平仓，持仓价值按当时收盘价折算
          </div>
        </>
      )}

      {view === 'chart' && (
        <div className="card p-3">
          <div className="text-xs text-muted mb-1">净值曲线（各人归一到 0%，灰虚线 = 这只股票买入持有，黄虚线 = 上证指数）</div>
          {players.length
            ? <PvpNavChart players={players} bench={safe.bench}
                           bench5m={(rep as any)?.bench5m || []}
                           index5m={(rep as any)?.index5m || []} height={280} />
            : <div className="py-10 text-center text-xs text-muted">暂无回放数据</div>}
        </div>
      )}

      {view === 'k' && (
        <div className="card p-2">
          <div className="text-xs text-muted px-1 pb-1">买卖点（切到某个玩家，只看他的操作）</div>
          <div className="flex flex-wrap gap-1 px-1 pb-1">
            {players.map((p, i) => {
              const on = sel === p.user_id
              return (
                <button key={p.user_id}
                        onClick={() => setSel(on ? 'all' : p.user_id)}
                        className={`flex items-center gap-1 rounded px-2 py-0.5 text-[11px] border ${on ? 'border-transparent text-white' : 'border-line/60 text-muted'}`}
                        style={on ? { background: PCOLORS[i % PCOLORS.length] } : undefined}>
                  <Avatar avatar={(p as any).avatar} name={p.username} size={13}
                          color={on ? '#fff' : PCOLORS[i % PCOLORS.length]} />
                  {(p as any).nickname || p.username}{p.me ? '（你）' : ''}
                  <span className="opacity-70">{p.trade_count} 笔</span>
                </button>
              )
            })}
          </div>
          <div className="h-[40vh] md:h-72">
            {px.length ? (
              <PriceReplayChart
                bars={px}
                marks={marks}
                height="100%"
                color={selPlayer ? PCOLORS[Math.max(0, players.indexOf(selPlayer)) % PCOLORS.length] : '#4d8dff'}
              />
            ) : (
              <div className="h-full flex items-center justify-center text-xs text-muted">暂无行情数据</div>
            )}
          </div>
          <div className="text-[11px] text-muted px-1 pt-1 h-5 truncate">
            {selPlayer
              ? `${selPlayer.nickname || selPlayer.username}：${selPlayer.trade_count} 笔 · 胜率 ${selPlayer.win_rate}% · 收益率 ${pct(selPlayer.pnl_pct)} · 年化 ${pct(selPlayer.annual_pct ?? 0)}`
              : '点上面的玩家名字，只看他的买卖点'}
          </div>
          <div className="max-h-52 overflow-auto mt-1 divide-y divide-line/40">
            {marks.map((m, i) => (
              <div key={i} className="flex items-center gap-2 px-1 py-1 text-[11px]">
                <span className="num text-muted">{(m.ts || '').slice(5, 16)}</span>
                <span className={m.side === 'buy' ? 'text-up' : 'text-down'}>{m.side === 'buy' ? '买' : '卖'}</span>
                <span className="truncate">{m.name}</span>
                <span className="num ml-auto">{m.qty}股 @{Number(m.price).toFixed(2)}</span>
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  )
}

function TradeLine({ c, good }: { c: Closed; good?: boolean }) {
  return (
    <div className="flex items-center gap-2 text-[11px]">
      <span className="truncate min-w-0 flex-1">
        {c.name || c.code} <span className="text-muted">· {c.username}</span>
      </span>
      <span className="num text-muted shrink-0">{(c.buy_ts || '').slice(5, 10)}→{(c.sell_ts || '').slice(5, 10)}</span>
      <span className={`num shrink-0 ${good ? 'text-up' : 'text-down'}`}>
        {c.pnl >= 0 ? '+' : ''}{money(c.pnl)} ({pct(c.pnl_pct)})
      </span>
    </div>
  )
}
