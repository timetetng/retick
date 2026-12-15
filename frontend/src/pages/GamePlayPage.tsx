import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Avatar } from '../components/Avatar'
import { useNavigate, useParams } from 'react-router-dom'
import {
  api, dlog, type ChartBar, type GameMark, type GameState, type GameTickResp, type OrderRow,
  type SaveDetail, type TradeMark, type TradeRow,
} from '../lib/api'
import { TradeChart } from '../components/Charts'
import ConditionDialog from '../components/ConditionDialog'
import { cls, money, pct } from '../components/Shell'

function n2(v: any) { return v == null || v === '' ? '—' : Number(v).toFixed(2) }
function fmtVol(v: any) {
  if (v == null) return '—'
  const n = Number(v)
  return n >= 1e8 ? (n / 1e8).toFixed(2) + '亿' : (n / 1e4).toFixed(2) + '万'
}
function sideTone(v: any, pc: any) {
  const n = Number(v), p = Number(pc)
  if (!Number.isFinite(n) || !Number.isFinite(p) || !p) return undefined
  return n > p ? 'text-up' : n < p ? 'text-down' : undefined
}

const PCOLORS = ['#4d8dff', '#ff4d4f', '#f0b429', '#c86bfa', '#00c48c']
function playerColors(ids: number[]): Record<number, string> {
  const m: Record<number, string> = {}
  ids.forEach((id, i) => { m[id] = PCOLORS[i % PCOLORS.length] })
  return m
}

const PERIODS: [string, string][] = [['m5', '5分K'], ['m5d', '3日K'], ['intraday', '分时'], ['intraday5', '近5日'], ['day', '日K']]

const BOARD_LABEL: Record<string, string> = { main: '主板', gem: '创业板', star: '科创板', bj: '北交所' }
export function boardLabel(b?: string) { return BOARD_LABEL[b || ''] || 'A股' }

export default function GamePlayPage() {
  const { id } = useParams()
  const gid = Number(id)
  const nav = useNavigate()

  const [st, setSt] = useState<GameState | null>(null)
  const [detail, setDetail] = useState<SaveDetail | null>(null)
  const [bars, setBars] = useState<ChartBar[]>([])
  const [marks, setMarks] = useState<TradeMark[]>([])
  const [orders, setOrders] = useState<OrderRow[]>([])
  const [trades, setTrades] = useState<TradeRow[]>([])
  const [err, setErr] = useState('')
  const [msg, setMsg] = useState('')
  const [flash, setFlash] = useState<string | null>(null)
  const [advancing, setAdvancing] = useState(false)
  const [playing, setPlaying] = useState(false)
  const [speed, setSpeed] = useState(1.0)
  const [period, setPeriod] = useState<'m5' | 'm5d' | 'intraday' | 'intraday5' | 'day'>('m5')
  const [tab, setTab] = useState<'order' | 'positions' | 'orders' | 'trades'>('order')

  const [side, setSide] = useState<'buy' | 'sell'>('buy')
  const [orderType, setOrderType] = useState<'limit' | 'market'>('market')
  const [price, setPrice] = useState('')
  const [qty, setQty] = useState('100')
  const [condOpen, setCondOpen] = useState(false)
  /** 玩家配色：联机页里买卖点用同一套颜色，图例与按钮一一对应 */
  const [hidden, setHidden] = useState<Record<number, boolean>>({})
  const [prevClose, setPrevClose] = useState<number | null>(null)
  const [qt, setQt] = useState<any | null>(null)
  const [idx, setIdx] = useState<any[]>([])
  /** 观战对象：0 = 看自己；别人 = 看他的实时视角（服务端已裁剪） */
  const [watch, setWatch] = useState(0)
  const [watched, setWatched] = useState<any | null>(null)

  const code = st?.game.code || ''
  // 随机抽股的房间在结算前打码：不显示代码/名字（结算页揭晓）
  const masked = !!st?.game.masked && st?.game.status !== 'settled'
  const codeShow = masked ? '神秘股' : code
  const nameShow = masked ? `神秘股（${boardLabel(st?.game.board)}）` : (st?.game.name || '')
  const saveId = st?.game.my_save_id || 0
  const me = st?.players.find(p => p.me)
  const others = useMemo(() => (st?.players || []).filter(p => !p.me), [st])

  const loadState = useCallback(async () => {
    try {
      const s = await api.gameState(gid)
      setSt(s)
      if (s.settled) nav(`/games/${gid}/result`, { replace: true })
      if (s.game.status === 'waiting') nav(`/games/${gid}/lobby`, { replace: true })
      return s
    } catch (e: any) { setErr(e.message); return null }
  }, [gid])

  // 只应用当前视角的响应：切周期/切观战对象时旧请求可能后到，
  // 不过期校验会把旧的 K 线画到新视图上。
  const viewRef = useRef('')

  const loadMine = useCallback(async (sid: number, c: string, p: string) => {
    if (!sid) return
    const key = `${sid}:${c}:${p}`
    viewRef.current = key
    const [qtRaw, d, ch, mk, od, tr, gm, ix] = await Promise.allSettled([
      api.quote(sid, c),
      api.saveDetail(sid), api.chart(sid, c, p, p === 'm5d' ? 3 : p === 'day' ? 120 : 48), api.marks(sid, c),
      api.orders(sid, 'open'), api.trades(sid), api.gameMarks(gid),
      // 指数参考条跟着推进走，别一直停在进入页面那天
      api.indices(sid),
    ])
    if (viewRef.current !== key) return
    if (qtRaw.status === 'fulfilled') {
      const q = qtRaw.value as any
      setQt(q); setPrevClose(q?.prev_close ?? null)
    }
    if (d.status === 'fulfilled') setDetail(d.value)
    if (ch.status === 'fulfilled') setBars(ch.value.bars)
    if (mk.status === 'fulfilled') setMarks(mk.value.marks)
    if (od.status === 'fulfilled') setOrders(od.value.orders)
    if (tr.status === 'fulfilled') setTrades(tr.value.trades)
    if (ix.status === 'fulfilled') setIdx((ix.value as any).indices || [])
    let all: TradeMark[] = mk.status === 'fulfilled' ? [...mk.value.marks] : []
    if (gm.status === 'fulfilled') {
      // 合并所有人的买卖点（服务端已裁剪到 min tick），每人一种颜色 + 名字首字前缀
      const pal = playerColors(st?.players?.map(p => p.user_id) || [])
      const nameOf = new Map((st?.players || []).map(p => [p.user_id, p.username]))
      const avOf = new Map((st?.players || []).map(p => [p.user_id, (p as any).avatar || '']))
      for (const g of gm.value.marks as GameMark[]) {
        const color = pal[g.user_id] || '#4d8dff'
        const label = (nameOf.get(g.user_id) || g.username || '?').slice(0, 1)
        const av = avOf.get(g.user_id) || ''
        all.push({
          ts: g.ts, code: g.code, name: g.username, side: g.side,
          price: g.price, qty: g.qty, fee: g.fee, eff_price: g.eff_price,
          owner_color: g.me ? '#4d8dff' : color,
          owner_label: g.me ? '我' : label,
          owner_avatar: g.me ? '' : av,
          owner_id: g.user_id,
        } as any)
      }
    }
    all.sort((a, b) => a.ts.localeCompare(b.ts))
    setMarks(all)
  }, [gid])

  /** 把一体化推进返回的数据落到界面（联机图 + 双方买卖点） */
  const applyMine = useCallback((r: GameTickResp) => {
    if (r.quote) { setQt(r.quote as any); setPrevClose((r.quote as any)?.prev_close ?? null) }
    if (r.detail) setDetail(r.detail)
    if (r.chart) setBars(r.chart.bars)
    if (r.detail) setOrders(r.detail.orders)
    if (r.trades) setTrades(r.trades.trades)
    if (r.indices) setIdx((r.indices as any).indices || [])
    if (!r.marks || !r.game_marks) return
    const base: TradeMark[] = [...r.marks.marks]
    // 合并所有人的买卖点（服务端已裁剪到 min tick），每人一种颜色 + 头像/名字首字
    const pal = playerColors(st?.players?.map(p => p.user_id) || [])
    const nameOf = new Map((st?.players || []).map(p => [p.user_id, p.username]))
    const avOf = new Map((st?.players || []).map(p => [p.user_id, (p as any).avatar || '']))
    for (const g of r.game_marks.marks as GameMark[]) {
      const av = avOf.get(g.user_id) || ''
      base.push({
        ts: g.ts, code: g.code, name: g.username, side: g.side,
        price: g.price, qty: g.qty, fee: g.fee, eff_price: g.eff_price,
        owner_color: g.me ? '#4d8dff' : (pal[g.user_id] || '#4d8dff'),
        owner_label: g.me ? '我' : (nameOf.get(g.user_id) || g.username || '?').slice(0, 1),
        owner_avatar: g.me ? '' : av,
        owner_id: g.user_id,
      } as any)
    }
    base.sort((a, b) => a.ts.localeCompare(b.ts))
    setMarks(base)
  }, [st])

  useEffect(() => {
    if (!saveId) return
    loadMine(saveId, code, period)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hidden])

  // 观战：拉某个玩家的实时视角（别人的 tick 已按 min(双方) 裁剪）
  const loadWatch = useCallback(async () => {
    if (!watch) { setWatched(null); return }
    try {
      const r = await api.gameWatch(gid, watch, period, period === 'm5d' ? 3 : period === 'day' ? 120 : 48)
      setWatched(r)
    } catch (e: any) { setWatched(null); setErr(e.message) }
  }, [gid, watch, period])

  useEffect(() => { loadWatch() }, [loadWatch])
  useEffect(() => {
    if (!watch) return
    const t = setInterval(() => { loadWatch() }, 3000)
    return () => clearInterval(t)
  }, [loadWatch, watch])

  const refreshAll = useCallback(async () => {
    // 状态与图表并行拉：串行会多等一趟往返
    const [s] = await Promise.all([
      loadState(),
      loadMine(saveId, code, period),
    ])
    if (s && s.game.my_save_id && s.game.my_save_id !== saveId) {
      await loadMine(s.game.my_save_id, s.game.code, period)
    }
  }, [loadState, loadMine, period, saveId, code])

  useEffect(() => { refreshAll() }, [refreshAll])

  // 轮询：别人也在推进，需要看见裁剪后的最新状态
  useEffect(() => {
    const t = setInterval(() => { loadState() }, 3000)
    return () => clearInterval(t)
  }, [loadState])

  // 自动播放：等这一根跑完再排下一根，别让请求积压（同单机交易页）
  const advanceRef = useRef<null | (() => Promise<void>)>(null)
  useEffect(() => {
    dlog(`pvp autoplay effect playing=${playing} speed=${speed}`)
    if (!playing) return
    let alive = true
    let timer = 0
    const loop = async () => {
      if (!alive) { dlog('pvp autoplay loop: not alive'); return }
      try { await advanceRef.current?.() } catch (e: any) { dlog(`pvp autoplay threw: ${e?.message || e}`) }
      if (!alive) { dlog('pvp autoplay loop: became not alive'); return }
      timer = window.setTimeout(loop, speed * 1000)
    }
    timer = window.setTimeout(loop, speed * 1000)
    return () => {
      alive = false
      clearTimeout(timer)
      dlog(`pvp autoplay cleanup playing=${playing} speed=${speed}`)
    }
  }, [playing, speed])

  // 连点最多再补一根（同单机交易页）
  const advBusy = useRef(false)
  const advQueue = useRef(0)

  async function doAdvance() {
    if (advBusy.current) { advQueue.current = 1; return }
    advBusy.current = true
    setAdvancing(true)
    // 这次推进属于哪个视角；切走之后不再刷新界面
    const mine = `${saveId}:${code}:${period}`
    try {
      while (true) {
        // 推进 + 状态 + 图 + 报价 + 指数 + 买卖点，一次请求拿全
        // （拆成多次调用时每次都要过一遍 App 与后端之间的桥，固定开销叠起来就是一两秒）
        const r = await api.gameTick(gid, {
          save_id: saveId, code, period,
          count: period === 'm5d' ? 3 : period === 'day' ? 120 : 48,
          advance: true, pool: true, marks: true, trades: true,
        })
        const fills = (r.advance as any)?.fills || []
        if (fills.length) {
          setFlash(fills.map((f: any) => `成交！${f.side === 'buy' ? '买' : '卖'} ${codeShow} ${f.qty}股 @${f.price}`).join(' / '))
          setTimeout(() => setFlash(null), 2600)
        }
        const done = !!(r.advance as any)?.done
        const settled = !!(r.advance as any)?.settled
        if (r.state) setSt(r.state)
        // 视角切走了就停手：别再拿旧视角的 tick 刷当前的图
        if (viewRef.current && viewRef.current !== mine) { advQueue.current = 0; break }
        if (!done) applyMine(r)
        if (done) {
          dlog(`pvp advance done settled=${settled}`)
          advQueue.current = 0
          setPlaying(false)
          if (settled) { nav(`/games/${gid}/result`, { replace: true }); return }
          setMsg('我已走完区间，等其他人走完或限时结束')
          break
        }
        if (advQueue.current <= 0) break
        advQueue.current -= 1
      }
    } catch (e: any) {
      const m = String(e?.message || e)
      dlog(`pvp advance err: ${m}`)
      setErr(m)
      // 只有「本局已结束」这类不可恢复的错才停自动播放；
      // 偶发的 database is locked / 超时让循环下一根自己重试，别把播放打断
      if (/已结算|还没开始|时间到/.test(m)) setPlaying(false)
    }
    finally { advQueue.current = 0; advBusy.current = false; setAdvancing(false) }
  }
  advanceRef.current = doAdvance

  const holding = detail?.account?.positions?.find(p => p.code === code)
  // 最后一根必须是非 blank 的真实 K：3日K/分时 横轴是固定 48 槽，尾部可能是 blank（close 为 0），
  // 直接取 bars[last] 会让「全仓/半仓」用价格 0 计算 → 按钮像没反应。
  const cur = (() => {
    for (let i = bars.length - 1; i >= 0; i--) {
      const b: any = bars[i]
      if (!b.blank && b.close != null) return b
    }
    return null
  })()
  // 现价：行情快照 > 当前 K 收盘
  const lastPx = Number(qt?.last) || Number(cur?.close) || 0

  async function submit() {
    setMsg('')
    if (!saveId) return
    const n = Number(qty) || 0
    if (n <= 0) { setMsg('数量不对'); return }
    try {
      const body: any = { code, side, order_type: orderType, qty: n }
      if (orderType !== 'market') body.price = Number(price) || null
      const r = await api.order(saveId, body)
      setMsg(`已挂 #${r.order_id}${r.frozen ? `，冻结 ${money(r.frozen)}` : ''}`)
      await refreshAll()
    } catch (e: any) { setMsg(e.message) }
  }

  async function cancel(oid: number) {
    try { await api.cancel(saveId, oid); await refreshAll() } catch (e: any) { setErr(e.message) }
  }

  // 快捷比例
  function quickRow(set: (v: string) => void, sell: boolean) {
    return (
      <div className="grid grid-cols-4 gap-1">
        {([['1/4', 0.25], ['1/3', 1 / 3], ['1/2', 0.5], ['全仓', 1]] as [string, number][]).map(([label, f]) => (
          <button key={label} type="button"
                  onClick={() => {
                    if (sell) {
                      const avail = holding?.avail_qty ?? 0
                      const n = Math.floor(avail * f / 100) * 100
                      set(n > 0 ? String(n) : '')
                    } else {
                      const px = orderType === 'market'
                        ? (lastPx || Number(price) || 0) : (Number(price) || lastPx || 0)
                      const cash = detail?.account?.cash ?? 0
                      if (!px || px <= 0) return
                      const cost = (k: number) => {
                        const amt = px * k
                        return amt + Math.max(5, amt * 0.00025) + amt * 0.00001
                      }
                      let n = Math.floor(cash * f / (px * 100 * 1.00026)) * 100
                      while (n > 0 && cost(n) > cash * f + 1e-6) n -= 100
                      set(n > 0 ? String(n) : '')
                    }
                  }}
                  className="py-1 rounded bg-line/50 text-[10px] text-muted">{label}</button>
        ))}
      </div>
    )
  }

  function condText(o: OrderRow) {
    const k = o.trigger_kind || ''
    const v = o.trigger_value ?? 0
    const cond = k.startsWith('pct')
      ? `${k.endsWith('ge') ? '涨' : '跌'} ${v}%`
      : `${k.endsWith('ge') ? '≥' : '≤'} ${v.toFixed(2)}`
    const act = (o.exec_kind || 'market') === 'limit'
      ? `限价 ${o.exec_price?.toFixed(2) ?? ''}` : '市价'
    return `${cond} → ${act}`
  }

  const orderPanel = (
    <div className="p-2 space-y-1.5 text-xs">
      <div className="grid grid-cols-2 gap-1">
        <button onClick={() => setSide('buy')}
                className={`py-1.5 rounded text-xs ${side === 'buy' ? 'bg-up text-white' : 'bg-line/60 text-muted'}`}>买入</button>
        <button onClick={() => setSide('sell')}
                className={`py-1.5 rounded text-xs ${side === 'sell' ? 'bg-down text-black' : 'bg-line/60 text-muted'}`}>卖出</button>
      </div>
      <div className="grid grid-cols-3 gap-1">
        {([['market', '市价'], ['limit', '限价'], ['cond', '条件']] as const).map(([k, l]) => (
          <button key={k}
                  onClick={() => {
                    if (k === 'cond') { setCondOpen(true); return }
                    setOrderType(k as any)
                  }}
                  className={`py-1 rounded text-xs ${orderType === k ? 'bg-accent text-white' : 'bg-line/60 text-muted'}`}>{l}</button>
        ))}
      </div>
      {orderType !== 'market' && (
        <label className="block">
          <span className="label">委托价（默认现价，可改）</span>
          <input className="input num !py-1 !text-xs" inputMode="decimal"
                 value={price} onChange={e => setPrice(e.target.value)} />
        </label>
      )}
      <label className="block">
        <span className="label">数量（100 的倍数）</span>
        <input className="input num !py-1 !text-xs" inputMode="numeric"
               value={qty} onChange={e => setQty(e.target.value)} />
      </label>
      <div className="grid grid-cols-4 gap-1">
        {[100, 500, 1000, 2000].map(n => (
          <button key={n} onClick={() => setQty(String(n))}
                  className="py-1 rounded bg-line/50 text-[10px] text-muted">{n}</button>
        ))}
      </div>
      {quickRow(setQty, side === 'sell')}
      <button onClick={submit}
              className={`w-full py-2 rounded text-xs font-medium ${side === 'buy' ? 'bg-up text-white' : 'bg-down text-black'}`}>
        {side === 'buy' ? '买入' : '卖出'} {codeShow}
      </button>
      {msg && <div className="text-[11px] text-accent break-all">{msg}</div>}
      {holding && (
        <div className="text-[11px] text-muted num">
          持仓 {holding.qty} · 可卖 {holding.avail_qty} · 成本 {holding.cost.toFixed(2)}
        </div>
      )}
      {detail?.account && (
        <div className="pt-2 mt-1 border-t border-line space-y-0.5 text-[11px]">
          {([
            ['总资产', money(detail.account.nav), ''],
            ['可用', money(detail.account.cash), ''],
            ['市值', money(detail.account.market_value), ''],
            ['总盈亏', `${money(detail.account.pnl)} (${pct(detail.account.pnl_pct)})`, cls(detail.account.pnl)],
            ['今日盈亏', `${money(detail.account.today_pnl ?? 0)} (${pct(detail.account.today_pnl_pct ?? 0)})`, cls(detail.account.today_pnl ?? 0)],
            ['本月盈亏', `${money(detail.account.month_pnl ?? 0)} (${pct(detail.account.month_pnl_pct ?? 0)})`, cls(detail.account.month_pnl ?? 0)],
            ['持仓盈亏', `${money(detail.account.position_pnl ?? 0)} (${pct(detail.account.position_pnl_pct ?? 0)})`, cls(detail.account.position_pnl ?? 0)],
          ] as [string, string, string][]).map(([k, v, c]) => (
            <div key={k} className="flex justify-between"><span className="text-muted">{k}</span><span className={`num ${c}`}>{v}</span></div>
          ))}
        </div>
      )}
    </div>
  )

  const tables = (
    <div className="text-[11px]">
      {tab === 'positions' && (
        <div className="divide-y divide-line/40">
          {(detail?.account?.positions ?? []).map(p => (
            <div key={p.code} className="flex items-center gap-2 px-2 py-1.5">
              <div className="min-w-0 flex-1">
                <div className="flex gap-1.5"><span className="num text-muted">{masked ? '神秘股' : p.code}</span><span className="truncate">{masked ? boardLabel((st!.game as any).board) : p.name}</span></div>
                <div className="num text-muted">{p.qty} 股 · 可卖 {p.avail_qty} · 成本 {p.cost.toFixed(2)}</div>
              </div>
              <div className="text-right shrink-0">
                <div className="num">{p.last.toFixed(2)}</div>
                <div className={`num ${cls(p.pnl)}`}>{p.pnl >= 0 ? '+' : ''}{p.pnl.toFixed(2)}</div>
              </div>
            </div>
          ))}
          {!(detail?.account?.positions ?? []).length && <div className="px-2 py-3 text-muted">空仓</div>}
        </div>
      )}
      {tab === 'orders' && (
        <div className="divide-y divide-line/40">
          {orders.map(o => (
            <div key={o.id} className="flex items-center gap-2 px-2 py-1.5">
              <div className="min-w-0 flex-1">
                <div className="flex gap-1.5">
                  <span className="num text-muted">{masked ? '神秘股' : o.code}</span>
                  <span className={o.side === 'buy' ? 'text-up' : 'text-down'}>{o.side === 'buy' ? '买' : '卖'}</span>
                  <span className="text-muted">{o.order_type === 'market' ? '市价' : o.order_type === 'trigger' ? '条件' : '限价'}</span>
                </div>
                <div className="num text-slate-300">
                  {o.order_type === 'trigger'
                    ? `${condText(o)} × ${o.qty}`
                    : `${o.price != null ? o.price.toFixed(2) : '市价'} × ${o.qty}`}
                </div>
              </div>
              <button className="shrink-0 px-2.5 py-1 rounded bg-line/80 text-[11px]" onClick={() => cancel(o.id)}>撤单</button>
            </div>
          ))}
          {!orders.length && <div className="px-2 py-3 text-muted">无挂单</div>}
        </div>
      )}
      {tab === 'trades' && (
        <div className="divide-y divide-line/40">
          {trades.map(t => (
            <div key={t.id} className="flex items-center gap-2 px-2 py-1.5">
              <div className="min-w-0 flex-1">
                <div className="flex gap-1.5">
                  <span className="num text-muted">{t.ts.slice(5, 16)}</span>
                  <span className={t.side === 'buy' ? 'text-up' : 'text-down'}>{t.side === 'buy' ? '买' : '卖'}</span>
                </div>
                <div className="num text-slate-300">{t.qty} 股 @ {t.price.toFixed(2)}</div>
              </div>
              <div className="num text-muted shrink-0">{t.fee.toFixed(2)}</div>
            </div>
          ))}
          {!trades.length && <div className="px-2 py-3 text-muted">无成交</div>}
        </div>
      )}
    </div>
  )

  useEffect(() => {
    if (!saveId) return
    api.indices(saveId).then(r => setIdx(r.indices || [])).catch(() => {})
  }, [saveId, detail?.account?.date])

  const remain = st?.remaining_sec ?? null
  const low = remain != null && remain <= 60

  if (!st) {
    return <div className="max-w-2xl mx-auto p-4 text-xs text-muted">{err || '加载中…'}</div>
  }

  return (
    <div className="h-full flex flex-col bg-bg text-slate-200 overflow-hidden">
      {/* 顶部：倒计时 + 我的净值 + 推进 */}
      <header className="shrink-0 border-b border-line bg-panel/70">
        {/* 允许换行：手机竖屏一行放不下，倍率条会被挤出屏幕 */}
        <div className="flex flex-wrap items-center gap-1.5 px-2 py-1 min-h-9 text-xs min-w-0">
          <button className="btn-ghost !px-1.5 !py-1 text-xs shrink-0" onClick={() => nav(`/games`)}>房间</button>
          <span className="font-medium truncate max-w-[6em] shrink-0">{nameShow}</span>
          <span className="num text-muted shrink-0">{masked ? '' : code}</span>
          <span className={`num shrink-0 font-semibold ${low ? 'text-up' : 'text-slate-100'}`}>
            {remain != null ? `⏱ ${Math.floor(remain / 60)}:${String(remain % 60).padStart(2, '0')}` : ''}
          </span>
          <span className="flex-1 min-w-0" />
          {me && (
            <span className="num shrink-0 whitespace-nowrap">
              <span className="text-slate-100">{money(me.nav)}</span>
              <span className={`ml-1 ${cls(me.pnl)}`}>{pct(me.pnl_pct)}</span>
            </span>
          )}
          {/* 不进 disabled：连点交给 advQueue 排队，否则飞行期间的点击全丢 */}
          <button className={`btn-primary !px-2 !py-1 text-xs shrink-0 ${advancing ? 'opacity-60' : ''}`}
                  onClick={doAdvance}>下一根</button>
          <button className={`!px-2 !py-1 rounded-lg text-xs shrink-0 ${playing ? 'bg-accent text-white' : 'bg-line/60 text-slate-200'}`}
                  onClick={() => { dlog(`pvp play btn clicked playing=${playing}`); setPlaying(p => !p) }}>{playing ? '⏸' : '▶'}</button>
          {/* 倍率：手机竖屏也要能调，所以不再 hidden */}
          <input type="range" min={0.2} max={5} step={0.2} value={speed}
                 onChange={e => setSpeed(Number(e.target.value))}
                 className="w-14 sm:w-16 accent-[#4d8dff] shrink-0" />
          <span className="num text-muted shrink-0 text-[10px] w-7 text-right">{speed.toFixed(1)}s</span>
        </div>
      </header>

      <main className="flex-1 min-h-0 overflow-y-auto md:overflow-hidden flex flex-col">
        {/* 成交提示放左上角：右上角是「下一根」，之前放右边会把它挡得点不到 */}
        {flash && (
          <div className="absolute left-2 top-12 z-40 max-w-[50%] rounded-lg bg-accent/90 text-white px-2.5 py-1 text-[11px]">
            {flash}
          </div>
        )}

        {/* 指数参考条 */}
        {!!idx.length && (
          <div className="shrink-0 flex gap-2 px-2 py-1 overflow-x-auto border-b border-line/60 text-[10px]">
            {idx.filter(x => x.kind === 'index').map(x => (
              <span key={x.code} className="shrink-0 flex gap-1 whitespace-nowrap">
                <span className="text-muted/80">{x.name}</span>
                <span className="num">{Number(x.close).toFixed(2)}</span>
                <span className={`num ${cls(x.pct)}`}>{Number(x.pct) >= 0 ? '+' : ''}{Number(x.pct).toFixed(2)}%</span>
              </span>
            ))}
          </div>
        )}

        {/* 对手卡片条（手机横滑 / 桌面一行） */}
        <div className="shrink-0 flex gap-1.5 px-2 py-1.5 overflow-x-auto border-b border-line/60">
          <div className="shrink-0 rounded-md bg-line/40 px-2 py-1 min-w-[7.5rem]">
            <div className="text-[10px] text-muted flex gap-1">我 <span className="num">{me?.tick_date ?? ''}</span></div>
            <div className="num text-[11px] flex gap-1.5">
              <span>{money(me?.nav ?? 0)}</span>
              <span className={cls(me?.pnl ?? 0)}>{pct(me?.pnl_pct ?? 0)}</span>
            </div>
          </div>
          {others.map(p => {
            const on = watch === p.user_id
            return (
            <button key={p.user_id} onClick={() => setWatch(w => (w === p.user_id ? 0 : p.user_id))}
              className={`shrink-0 rounded-md px-2 py-1 min-w-[7.5rem] text-left border ${on ? 'border-accent bg-accent/15' : 'border-transparent bg-line/30'}`}>
              <div className="text-[10px] text-muted flex gap-1 items-center">
                <Avatar avatar={(p as any).avatar} name={p.username} size={13} />
                <span className="truncate max-w-[4.5em]">{(p as any).nickname || p.username}</span>
                <span className="num">{p.tick_date}</span>
                {p.ahead_of_me && <span className="text-[9px] text-muted">已领先</span>}
                {on && <span className="text-[9px] text-accent">观战中</span>}
              </div>
              <div className="num text-[11px] flex gap-1.5">
                <span>{money(p.nav)}</span>
                <span className={cls(p.pnl)}>{pct(p.pnl_pct)}</span>
              </div>
              <div className="text-[9px] text-muted truncate">
                {p.positions.length ? p.positions.map(x => `${masked ? '神秘股' : x.code}×${x.qty}`).join(' ') : '空仓'}
              </div>
            </button>
          )})}
        </div>

        <div className="flex flex-col md:flex-row md:flex-1 md:min-h-0">
          {/* 中：图 */}
          <section className="min-w-0 flex flex-col md:flex-1 md:min-h-0">
            <div className="flex items-center gap-1 px-2 py-1 text-xs shrink-0">
              <span className="font-medium truncate">{nameShow}</span>
              <span className="num text-muted">{masked ? '' : code}</span>
              <span className={`num font-semibold ${cls(qt?.chg ?? 0)}`}>{qt?.last != null ? Number(qt.last).toFixed(2) : (cur ? cur.close.toFixed(2) : '—')}</span>
              {qt && (
                <span className={`num text-[10px] ${cls(qt.chg ?? 0)}`}>
                  {(qt.chg ?? 0) >= 0 ? '+' : ''}{Number(qt.chg ?? 0).toFixed(2)} {Number(qt.chg_pct ?? 0) >= 0 ? '+' : ''}{Number(qt.chg_pct ?? 0).toFixed(2)}%
                </span>
              )}
              <span className="flex-1 min-w-2" />
              {PERIODS.map(([k, l]) => (
                <button key={k} onClick={() => setPeriod(k as any)}
                        className={`shrink-0 px-1.5 py-0.5 rounded ${period === k ? 'bg-line text-white' : 'text-muted'}`}>{l}</button>
              ))}
            </div>
            {/* 买卖点玩家图例：点一下切换该玩家显示/隐藏 */}
            {st.players.length > 1 && (
              <div className="flex flex-wrap items-center gap-1 px-2 pb-1 text-[10px] shrink-0">
                <span className="text-muted/70">买卖点</span>
                {st.players.map(p => {
                  const color = p.me ? '#4d8dff' : (playerColors(st.players.map(x => x.user_id))[p.user_id] || '#4d8dff')
                  const off = !!hidden[p.user_id]
                  return (
                    <button key={p.user_id}
                            onClick={() => setHidden(h => ({ ...h, [p.user_id]: !h[p.user_id] }))}
                            className={`flex items-center gap-1 rounded px-1 py-0.5 border ${off ? 'border-line/60 text-muted line-through' : 'border-transparent text-slate-200'}`}>
                      <Avatar avatar={off ? null : (p as any).avatar} name={p.username}
                              size={13} color={off ? '#3a4557' : color} />
                      {p.me ? '我' : ((p as any).nickname || p.username)}
                    </button>
                  )
                })}
              </div>
            )}
            <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 px-2 pb-1 text-[10px] shrink-0">
              {(() => {
                const pc = qt?.prev_close
                const items: [string, string, string | undefined][] = [
                  ['今开', n2(qt?.open), sideTone(qt?.open, pc)],
                  ['最高', n2(qt?.high), sideTone(qt?.high, pc)],
                  ['最低', n2(qt?.low), sideTone(qt?.low, pc)],
                  ['昨收', n2(pc), undefined],
                  ['总手', qt?.volume != null ? fmtVol(Number(qt.volume) / 100) : '—', undefined],
                  ['金额', fmtVol(qt?.amount), undefined],
                  ['量比', qt?.volume_ratio == null ? '—' : Number(qt.volume_ratio).toFixed(2), undefined],
                ]
                return items.map(([k, v, c]) => (
                  <span key={k} className="flex gap-1 whitespace-nowrap">
                    <span className="text-muted/70">{k}</span>
                    <span className={c ?? 'text-slate-300'}>{v}</span>
                  </span>
                ))
              })()}
            </div>
            {watch !== 0 && (
              <div className="shrink-0 px-2 py-0.5 text-[10px] bg-accent/15 text-accent">
                观战中：{watched?.username || '对方'} · 进度 {watched?.ts?.slice(5, 16) || '…'}
                {watched?.capped && <span className="text-muted">（他已领先，只显示到你当前进度）</span>}
                <button className="ml-2 underline" onClick={() => setWatch(0)}>回到自己</button>
              </div>
            )}
            <div className="h-[30vh] sm:h-[34vh] md:h-auto md:flex-1 min-h-0 relative shrink-0 md:shrink">
              {(() => {
                // 观战时用对方的 K 线/买卖点，且不画自己的成本线（那是自己的仓位）
                const wb: ChartBar[] = watch ? (watched?.bars || []) : bars
                const wm: TradeMark[] = watch
                  ? (watched?.marks || []).map((m: any) => ({ ...m, name: watched?.username || '', owner_color: '#f0b429', owner_label: '' }))
                  : marks
                if (!wb.length) {
                  return (
                    <div className="h-full flex items-center justify-center text-xs text-muted">
                      {watch ? '查看中…' : '还没有行情，点「下一根」开始推进'}
                    </div>
                  )
                }
                return (
                  <TradeChart period={period} bars={wb} marks={wm as any}
                              cost={watch ? null : (holding?.cost ?? null)} height="100%"
                              basePrice={watch ? (watched?.quote?.prev_close ?? null) : prevClose}
                              resetKey={`${watch ? 'w' + watch : code}-${period}`} />
                )
              })()}
            </div>
          </section>

          {/* 右：下单（桌面） */}
          <aside className="hidden md:block w-[230px] shrink-0 border-l border-line overflow-auto">
            {orderPanel}
          </aside>

          {/* 手机：tab + 内容 */}
          <div className="md:hidden flex flex-col shrink-0 border-t border-line">
            <div className="sticky top-0 z-10 bg-panel flex items-center gap-1 px-2 h-9 text-xs border-b border-line/60 overflow-x-auto">
              {([['order', '下单'], ['positions', `持仓 ${detail?.account?.positions?.length ?? 0}`],
                 ['orders', `挂单 ${orders.length}`], ['trades', '成交']] as const).map(([k, label]) => (
                <button key={k} onClick={() => setTab(k)}
                        className={`shrink-0 px-3 py-1.5 rounded-md text-[13px] ${tab === k ? 'bg-line text-white' : 'text-muted'}`}>
                  {label}
                </button>
              ))}
            </div>
            <div className="flex-1 min-h-0 overflow-auto">
              {tab === 'order' ? orderPanel : tables}
            </div>
          </div>
        </div>

        {/* 桌面底部表格 */}
        <div className="hidden md:flex shrink-0 h-40 border-t border-line flex-col">
          <div className="flex items-center gap-2 px-2 h-8 text-xs border-b border-line/60 shrink-0">
            {([['positions', `持仓 ${detail?.account?.positions?.length ?? 0}`],
               ['orders', `挂单 ${orders.length}`], ['trades', '成交']] as const).map(([k, label]) => (
              <button key={k} onClick={() => setTab(k)}
                      className={`px-2 py-0.5 rounded ${tab === k ? 'bg-line text-white' : 'text-muted'}`}>{label}</button>
            ))}
          </div>
          <div className="flex-1 min-h-0 overflow-auto">{tables}</div>
        </div>
      </main>

      {condOpen && (
        <ConditionDialog
          code={masked ? '神秘股' : code}
          name={masked ? boardLabel(st.game.board) : st.game.name}
          curClose={lastPx || null}
          holdQty={holding?.qty ?? 0}
          holdAvail={holding?.avail_qty ?? 0}
          cash={detail?.account?.cash ?? 0}
          defaultSide={side}
          onCancel={() => setCondOpen(false)}
          onSubmit={async body => {
            const r = await api.order(saveId, body)
            setMsg(`条件单已挂 #${r.order_id}${r.frozen ? `，冻结 ${money(r.frozen)}` : ''}`)
            setCondOpen(false)
            await refreshAll()
          }}
        />
      )}
    </div>
  )
}
