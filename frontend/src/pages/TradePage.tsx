import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useParams, useSearchParams } from 'react-router-dom'
import { api, dlog, type ChartBar, type Holding, type OrderRow, type PoolRow, type Quote, type TradeMark, type TradeRow } from '../lib/api'
import { TradeChart } from '../components/Charts'
import OrderPanel from '../components/OrderPanel'
import { Shell, cls, money, pct, useSaveDetail } from '../components/Shell'
import { cacheGet, cacheSet } from '../lib/cache'

const PERIODS: [string, string][] = [
  ['m5', '5分K'], ['m5d', '3日K'], ['intraday', '分时'], ['intraday5', '近5日'], ['day', '日K'], ['week', '周K'],
]

function yiq(v: number) {
  return v >= 1e8 ? (v / 1e8).toFixed(2) + '亿' : (v / 1e4).toFixed(0) + '万'
}
function wan(v: number) {
  return v >= 1e4 ? (v / 1e4).toFixed(2) + '万' : v.toFixed(0)
}

type BottomTab = 'positions' | 'orders' | 'trades'
type MobileTab = 'order' | BottomTab

export default function TradePage() {
  const { id } = useParams()
  const saveId = Number(id)
  const [sp, setSp] = useSearchParams()
  const lastCodeKey = `lastCode:${saveId}`
  // 切到别的页再回来时 URL 不带 code，接着看上次那只
  const code = sp.get('code') || localStorage.getItem(lastCodeKey) || '600036'
  const period = (sp.get('period') || 'm5') as 'day' | 'week' | 'm5' | 'm5d' | 'intraday' | 'intraday5'

  const { detail, err, setErr, refresh, setDetail } = useSaveDetail(saveId)
  const [pool, setPool] = useState<PoolRow[]>(() => cacheGet<any>(`pool:${saveId}`) ?? [])
  const [bars, setBars] = useState<ChartBar[]>(
    () => cacheGet<any>(`chart:${saveId}:${code}:${period}`)?.bars ?? [])
  const [synthetic, setSynthetic] = useState(
    () => !!cacheGet<any>(`chart:${saveId}:${code}:${period}`)?.synthetic)
  const [marks, setMarks] = useState<TradeMark[]>(
    () => cacheGet<any>(`marks:${saveId}:${code}`)?.marks ?? [])
  const [holdings, setHoldings] = useState<Holding[]>(
    () => cacheGet<any>(`marks:${saveId}:${code}`)?.holdings ?? [])
  const [trades, setTrades] = useState<TradeRow[]>(
    () => cacheGet<any>(`trades:${saveId}`)?.trades ?? [])
  const [quote, setQuote] = useState<Quote | null>(
    () => cacheGet<Quote>(`quote:${saveId}:${code}`) ?? null)
  const [orders, setOrders] = useState<OrderRow[]>([])
  const [bottom, setBottom] = useState<BottomTab>('positions')
  const [mobileTab, setMobileTab] = useState<MobileTab>('order')
  const [advancing, setAdvancing] = useState(false)
  const [stopPlay, setStopPlay] = useState(false)
  const [flash, setFlash] = useState<string | null>(null)
  const [q, setQ] = useState('')


  // 只应用「当前这只、当前周期」的响应。切股票/切周期时旧请求可能后到，
  // 不过期校验就会把别的股票的日K画到这只的 5 分K 上（闪一下无关股票）。
  const liveKey = useRef('')
  // 推进循环自己也要认目标：切走了就别再往新图上刷旧股票的 K 线
  const targetRef = useRef(`${saveId}:${code}:${period}`)
  targetRef.current = `${saveId}:${code}:${period}`

  const loadAux = useCallback(async (c: string, only: 'all' | 'chart' = 'all') => {
    const key = `${saveId}:${c}:${period}`
    liveKey.current = key
    // 只有整页加载才先回填缓存；推进 tick 时不能用旧缓存先画一遍，
    // 否则每根要重绘两次（旧数据一次、新数据一次）。
    if (only === 'all') {
      const cp = cacheGet<any>(`pool:${saveId}`)
      if (cp) setPool(cp)
      const ck = cacheGet<any>(`chart:${saveId}:${c}:${period}`)
      if (ck) { setBars(ck.bars); setSynthetic(!!ck.synthetic) }
      const cm = cacheGet<any>(`marks:${saveId}:${c}`)
      if (cm) { setMarks(cm.marks); setHoldings(cm.holdings) }
      const ct = cacheGet<any>(`trades:${saveId}`)
      if (ct) setTrades(ct)
    }

    // 各接口独立处理：一个慢/失败不能把 K 线一起清掉。
    // 行情快照也并进来一起发，原来是等上面四个都回来才发，白等一趟往返。
    const [kp, kk, km, kt, qq] = await Promise.allSettled([
      only === 'all' ? api.pool(saveId) : Promise.resolve(null as any),
      api.chart(saveId, c, period, period === 'm5d' ? 3 : period === 'm5' ? 48 : 160),
      only === 'all' ? api.marks(saveId, c) : Promise.resolve(null as any),
      only === 'all' ? api.trades(saveId) : Promise.resolve(null as any),
      api.quote(saveId, c),
    ])
    if (liveKey.current !== key) return
    if (kp.status === 'fulfilled' && kp.value) { setPool(kp.value.pool); cacheSet(`pool:${saveId}`, kp.value.pool) }
    if (kk.status === 'fulfilled') {
      setBars(kk.value.bars)
      setSynthetic(!!kk.value.synthetic)
      cacheSet(`chart:${saveId}:${c}:${period}`, kk.value)
    }
    if (km.status === 'fulfilled' && km.value) {
      setMarks(km.value.marks)
      setHoldings(km.value.holdings)
      cacheSet(`marks:${saveId}:${c}`, km.value)
    }
    if (kt.status === 'fulfilled' && kt.value) { setTrades(kt.value.trades); cacheSet(`trades:${saveId}`, kt.value) }
    if (qq.status === 'fulfilled') {
      setQuote(qq.value)
      cacheSet(`quote:${saveId}:${c}`, qq.value)
    }
    if (kk.status === 'rejected') {
      setErr(String((kk.reason as any)?.message || kk.reason))
    }
  }, [saveId, period, setErr])

  useEffect(() => { loadAux(code) }, [loadAux, code])
  useEffect(() => { localStorage.setItem(lastCodeKey, code) }, [lastCodeKey, code])
  // 所选股票不在池里（含 URL 未带 code 且没存过）时选池子第一只
  useEffect(() => {
    if (!pool.length) return
    if (!pool.some(p => p.code === code)) setParam('code', pool[0].code)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pool])
  useEffect(() => { if (detail) setOrders(detail.orders) }, [detail])

  // 最后一根真实 K：3日K/分时 的横轴尾部是 blank 槽（没有 close），不能直接取 bars[last]
  const cur = useMemo(() => {
    for (let i = bars.length - 1; i >= 0; i--) {
      const b: any = bars[i]
      if (!b.blank && b.close != null) return b
    }
    return null
  }, [bars])
  const lastPx = Number(quote?.last) || Number(cur?.close) || 0
  const holding = useMemo(() => holdings.find(h => h.code === code), [holdings, code])
  const preopen = detail?.preopen
  const [watched, setWatched] = useState(false)
  useEffect(() => {
    let alive = true
    api.watch(saveId).then(r => { if (alive) setWatched(r.watch.some(w => w.code === code)) }).catch(() => {})
    return () => { alive = false }
  }, [saveId, code])
  async function toggleWatch() {
    try {
      if (watched) await api.removeWatch(saveId, code)
      else await api.addWatch(saveId, code)
      setWatched(!watched)
    } catch (e: any) { setErr(e.message) }
  }

  // 切股票时行情快照重置（委托价由 OrderPanel 按 priceKey 自己重填）
  useEffect(() => {
    setQuote(cacheGet<Quote>(`quote:${saveId}:${code}`) ?? null)
  }, [code, saveId])

  // 连点排队：一次推进在飞的时候，后续点击不再被丢弃，而是记下来、
  // 上一推进回来立刻接着推。原来按钮 disabled 会把飞行期间的点击全吃掉，
  // 手感就被一次往返的时间（0.2~0.4s）锁死，比自动播放还慢。
  // 连点最多再补一根。不做无限排队——队列一长画面永远追不上点击，
  // 停手之后还在慢慢放。
  const advBusy = useRef(false)
  const advQueue = useRef(0)
  const setAdvQueueReset = () => { advQueue.current = 0 }

  useEffect(() => {
    dlog(`trade page mounted save=${saveId} code=${code} period=${period}`)
    return () => dlog('trade page unmounted')
  }, [])

  async function doAdvance() {
    if (advBusy.current) { advQueue.current = 1; return }
    advBusy.current = true
    setAdvancing(true)
    // 这一次推进属于哪只股票/哪个周期；切走之后不再刷新界面
    const mine = `${saveId}:${code}:${period}`
    try {
      while (true) {
        // 推进 + 账户 + 图 + 报价 + 指数 + 股票池 + 买卖点 + 成交，一次请求拿全。
        // 拆成六次调用时，每次都要过一次 App 与后端之间的桥，光固定开销就把一根 tick 拖到一秒。
        const r = await api.tick({
          save_id: saveId, code, period,
          count: period === 'm5d' ? 3 : period === 'm5' ? 48 : 160,
          advance: true, pool: true, marks: true, trades: true,
        })
        if (r.advance?.fills?.length) {
          setFlash(`成交 ${r.advance.fills.map(f => `${f.side === 'buy' ? '买' : '卖'} ${f.code} ${f.qty}股 @${f.price}`).join('，')}`)
          setTimeout(() => setFlash(null), 3200)
        }
        // 切了股票/周期就别再画了，否则旧 tick 的 K 线会闪到新图上
        if (targetRef.current !== mine) { advQueue.current = 0; break }
        if (r.advance?.settled) {
          setStopPlay(true)
          setAdvQueueReset()
          setErr('本局已走完区间，自动结算')
          break
        }
        setDetail(r.detail); cacheSet(`detail:${saveId}`, r.detail)
        if (r.pool) { setPool(r.pool.pool); cacheSet(`pool:${saveId}`, r.pool.pool) }
        setBars(r.chart.bars)
        setSynthetic(!!r.chart.synthetic)
        cacheSet(`chart:${saveId}:${code}:${period}`, r.chart)
        if (r.marks) {
          setMarks(r.marks.marks); setHoldings(r.marks.holdings)
          cacheSet(`marks:${saveId}:${code}`, r.marks)
        }
        if (r.trades) { setTrades(r.trades.trades); cacheSet(`trades:${saveId}`, r.trades) }
        setQuote(r.quote); cacheSet(`quote:${saveId}:${code}`, r.quote)
        if (r.advance?.settled) setStopPlay(true)
        if (advQueue.current <= 0) break
        advQueue.current -= 1
      }
    } catch (e: any) {
      dlog(`trade advance err: ${e?.message || e}`)
      const m = String(e?.message || e)
      setErr(m)
      if (/已结算/.test(m)) setStopPlay(true)
    }
    finally { advQueue.current = 0; advBusy.current = false; setAdvancing(false) }
  }

  async function cancel(oid: number) {
    try { await api.cancel(saveId, oid); await refresh() } catch (e: any) { setErr(e.message) }
  }

  function setParam(k: string, v: string) {
    const n = new URLSearchParams(sp)
    n.set(k, v)
    setSp(n, { replace: true })
  }

  const filteredPool = useMemo(
    () => (q ? pool.filter(p => p.code.includes(q) || (p.name || '').includes(q)) : pool),
    [pool, q])

  const curName = pool.find(p => p.code === code)?.name || holding?.name || code

  // 行情信息条：先把值格式化成字符串，避免类型混乱
  const pc = quote?.prev_close ?? 0
  const sideTone = (v?: number | null) =>
    v == null ? 'text-slate-300' : cls(pc ? v - pc : 0)
  const num2 = (v?: number | null) => (v == null ? '—' : v.toFixed(2))
  const quoteItems: { k: string; v: string; tone?: string }[] = [
    { k: '今开', v: num2(quote?.open), tone: sideTone(quote?.open) },
    { k: '最高', v: num2(quote?.high), tone: sideTone(quote?.high) },
    { k: '最低', v: num2(quote?.low), tone: sideTone(quote?.low) },
    { k: '昨收', v: num2(quote?.prev_close) },
    { k: '总手', v: quote?.volume != null ? wan(quote.volume / 100) : '—' },
    { k: '金额', v: quote?.amount != null ? yiq(quote.amount) : '—' },
    { k: '量比', v: quote?.volume_ratio == null ? '—' : quote.volume_ratio.toFixed(2) },
  ]

  // ---------- 表格 ----------
  const tables = (
    <div className="flex-1 overflow-auto text-[11px]">
      {bottom === 'positions' && (
        <table className="w-full min-w-[520px]">
          <thead className="text-muted sticky top-0 bg-panel">
            <tr><th className="text-left px-2 py-1 font-normal">代码</th>
              <th className="text-left font-normal">名称</th>
              <th className="text-right font-normal">持仓</th>
              <th className="text-right font-normal">可卖</th>
              <th className="text-right font-normal">成本</th>
              <th className="text-right font-normal">现价</th>
              <th className="text-right font-normal">浮动盈亏</th>
              <th className="text-right px-2 font-normal">操作</th></tr>
          </thead>
          <tbody>
            {holdings.map(h => {
              const pos = detail?.account?.positions?.find(p => p.code === h.code)
              const last = pos?.last ?? (h.code === code ? Number(cur?.close ?? 0) : 0)
              return (
              <tr key={h.code} className={`border-t border-line/40 ${h.code === code ? 'bg-line/40' : ''}`}>
                <td className="px-2 py-1 num text-muted">{h.code}</td>
                <td className="truncate max-w-[6em]">{h.name}</td>
                <td className="text-right num">{h.qty}</td>
                <td className={`text-right num ${h.avail_qty < h.qty ? 'text-muted' : ''}`}>{h.avail_qty}</td>
                <td className="text-right num">{h.cost.toFixed(2)}</td>
                <td className="text-right num">{last ? last.toFixed(2) : '—'}</td>
                <td className={`text-right num ${pos ? cls(pos.pnl) : 'text-muted'}`}>
                  {pos ? `${money(pos.pnl)} (${pct(pos.pnl_pct)})` : '—'}
                </td>
                <td className="text-right px-2">
                  <button className="text-accent" onClick={() => setParam('code', h.code)}>看盘</button>
                </td>
              </tr>
              )
            })}
            {!holdings.length && <tr><td colSpan={8} className="px-2 py-3 text-muted">空仓</td></tr>}
          </tbody>
        </table>
      )}
      {bottom === 'orders' && (
        <>
          {/* 手机：卡片式，撤单按钮固定在右侧，不用横向滚动 */}
          <div className="md:hidden divide-y divide-line/40">
            {orders.map(o => (
              <div key={o.id} className="flex items-center gap-2 px-2 py-2">
                <div className="min-w-0 flex-1">
                  <div className="flex items-baseline gap-1.5">
                    <span className="num text-[11px] text-muted">{o.code}</span>
                    <span className={`text-[11px] ${o.side === 'buy' ? 'text-up' : 'text-down'}`}>
                      {o.side === 'buy' ? '买入' : '卖出'}
                    </span>
                    <span className="text-[11px] text-muted">
                      {{ limit: '限价', market: '市价', stop: '止损', profit: '止盈' }[o.order_type] || o.order_type}
                    </span>
                  </div>
                  <div className="num text-[11px] text-slate-300">
                    {o.price != null ? o.price.toFixed(2) : '市价'} × {o.qty}
                    {o.filled_qty > 0 && <span className="text-muted"> 已成 {o.filled_qty}</span>}
                  </div>
                </div>
                <button
                  className="shrink-0 px-3 py-1.5 rounded-md bg-line/80 text-slate-100 text-[11px] active:bg-line"
                  onClick={() => cancel(o.id)}>撤单</button>
              </div>
            ))}
            {!orders.length && <div className="px-2 py-4 text-muted text-[11px]">无挂单</div>}
          </div>

          {/* 桌面：表格 */}
          <div className="hidden md:block">
            <table className="w-full">
              <thead className="text-muted sticky top-0 bg-panel">
                <tr><th className="text-left px-2 py-1 font-normal">代码</th>
                  <th className="font-normal">方向</th>
                  <th className="font-normal">类型</th>
                  <th className="text-right font-normal">价</th>
                  <th className="text-right font-normal">量</th>
                  <th className="text-right px-2 font-normal">操作</th></tr>
              </thead>
              <tbody>
                {orders.map(o => (
                  <tr key={o.id} className="border-t border-line/40">
                    <td className="px-2 py-1 num">{o.code}</td>
                    <td className={o.side === 'buy' ? 'text-up' : 'text-down'}>{o.side === 'buy' ? '买' : '卖'}</td>
                    <td>{{ limit: '限价', market: '市价', stop: '止损', profit: '止盈' }[o.order_type] || o.order_type}</td>
                    <td className="text-right num">{o.price ?? '—'}</td>
                    <td className="text-right num">{o.qty}</td>
                    <td className="text-right px-2">
                      <button className="text-up px-2 py-0.5 rounded hover:bg-line/60" onClick={() => cancel(o.id)}>撤单</button>
                    </td>
                  </tr>
                ))}
                {!orders.length && <tr><td colSpan={6} className="px-2 py-3 text-muted">无挂单</td></tr>}
              </tbody>
            </table>
          </div>
        </>
      )}
      {bottom === 'trades' && (
        <table className="w-full min-w-[420px]">
          <thead className="text-muted sticky top-0 bg-panel">
            <tr><th className="text-left px-2 py-1 font-normal">时间</th>
              <th className="text-left font-normal">代码</th>
              <th className="font-normal">方向</th>
              <th className="text-right font-normal">价</th>
              <th className="text-right font-normal">量</th>
              <th className="text-right px-2 font-normal">费用</th></tr>
          </thead>
          <tbody>
            {trades.map(t => (
              <tr key={t.id} className="border-t border-line/40">
                <td className="px-2 py-1 num text-muted">{t.ts.slice(5, 16)}</td>
                <td className="num">{t.code}</td>
                <td className={t.side === 'buy' ? 'text-up' : 'text-down'}>{t.side === 'buy' ? '买' : '卖'}</td>
                <td className="text-right num">{t.price.toFixed(2)}</td>
                <td className="text-right num">{t.qty}</td>
                <td className="text-right px-2 num text-muted">{t.fee.toFixed(2)}</td>
              </tr>
            ))}
            {!trades.length && <tr><td colSpan={6} className="px-2 py-3 text-muted">无成交</td></tr>}
          </tbody>
        </table>
      )}
    </div>
  )

  const bottomTabs = (
    <div className="flex items-center gap-2 px-2 h-8 text-xs border-b border-line/60 shrink-0">
      {([['positions', `持仓 ${holdings.length}`], ['orders', `挂单 ${orders.length}`],
         ['trades', '成交']] as [BottomTab, string][]).map(([k, label]) => (
        <button key={k} onClick={() => setBottom(k)}
                className={`px-2 py-0.5 rounded ${bottom === k ? 'bg-line text-white' : 'text-muted'}`}>
          {label}
        </button>
      ))}
    </div>
  )

  return (
    <Shell saveId={saveId} detail={detail} tab="trade" onAdvance={doAdvance} advancing={advancing} stopPlay={stopPlay}>
      <div className="h-full flex flex-col min-h-0 relative overflow-y-auto md:overflow-hidden">
        {flash && (
          <div className="absolute right-2 bottom-16 z-40 max-w-[80%] rounded-lg bg-accent/90 text-white
                          text-xs px-3 py-1.5 shadow-lg pointer-events-none">{flash}</div>
        )}
        {err && <div className="shrink-0 text-xs text-up px-3 py-1">{err}</div>}

        {/* ===== 手机端：股票横向切换条 ===== */}
        <div className="md:hidden shrink-0 flex gap-1 overflow-x-auto px-2 py-1 border-b border-line">
          {filteredPool.slice(0, 40).map(p => (
            <button key={p.code} onClick={() => setParam('code', p.code)}
                    className={`shrink-0 px-2 py-1 rounded text-[11px] border ${p.code === code ? 'border-accent bg-accent/15' : 'border-line/60'}`}>
              <span className="block leading-tight">{p.name || p.code}</span>
              <span className={`num block leading-tight ${cls(p.chg ?? 0)}`}>
                {p.last == null ? '—' : p.last.toFixed(2)}
              </span>
            </button>
          ))}
        </div>

        <div className="flex flex-col md:flex-row md:flex-1 md:min-h-0">
          {/* ===== 左：列表（仅桌面） ===== */}
          <aside className="hidden md:flex w-[13rem] shrink-0 flex-col border-r border-line">
            <div className="p-1.5">
              <input className="input !py-1 !text-xs" placeholder="代码/名称" value={q}
                     onChange={e => setQ(e.target.value)} />
            </div>
            <div className="flex-1 overflow-auto text-xs">
              {filteredPool.map(p => (
                <button key={p.code} onClick={() => setParam('code', p.code)}
                        title={`${p.code} ${p.name}`}
                        className={`w-full flex items-center gap-2 px-2 py-[5px] hover:bg-line/50 ${p.code === code ? 'bg-line/80' : ''}`}>
                  <span className="flex-1 min-w-0 truncate text-left">{p.name || p.code}</span>
                  <span className="num w-[3.3rem] text-right text-slate-200">
                    {p.last == null ? '—' : p.last.toFixed(2)}
                  </span>
                  <span className={`num w-[3rem] text-right ${cls(p.chg ?? 0)}`}>
                    {p.chg == null ? '' : pct(p.chg)}
                  </span>
                </button>
              ))}
              {!filteredPool.length && <div className="text-muted p-2">没有可交易股票</div>}
            </div>
          </aside>

          {/* ===== 中：图表 ===== */}
          <section className="flex-1 min-w-0 flex flex-col min-h-0">
            {/* 行情信息条 */}
            <div className="shrink-0 px-2 pt-1 pb-0.5 border-b border-line text-xs">
              <div className="flex items-baseline gap-2 flex-wrap">
                <span className="font-medium truncate max-w-[7em] text-[13px]">{curName}</span>
                <span className="num text-muted text-[11px]">{code}</span>
                <span className={`num text-xl font-semibold leading-none ${cls(quote?.chg_pct ?? 0)}`}>
                  {quote?.last != null ? quote.last.toFixed(2) : cur ? Number(cur.close).toFixed(2) : '—'}
                </span>
                <span className={`num text-[11px] ${cls(quote?.chg ?? 0)}`}>
                  {quote?.chg != null ? `${quote.chg >= 0 ? '+' : ''}${quote.chg.toFixed(2)}` : ''}
                  {quote?.chg_pct != null ? `  ${pct(quote.chg_pct)}` : ''}
                </span>
                <button onClick={toggleWatch} title={watched ? '移出自选' : '加入自选'}
                        className={`shrink-0 px-1.5 py-0.5 rounded border ${watched ? 'border-accent text-accent bg-accent/15' : 'border-line/60 text-muted hover:text-slate-200'}`}>
                  {watched ? '★ 已自选' : '☆ 加自选'}
                </button>
                <span className="flex-1 min-w-2" />
                {PERIODS.map(([k, label]) => (
                  <button key={k} onClick={() => setParam('period', k)}
                          className={`shrink-0 px-1.5 py-0.5 rounded ${period === k ? 'bg-line text-white' : 'text-muted'}`}>
                    {label}
                  </button>
                ))}
              </div>
              <div className="grid grid-cols-3 sm:grid-cols-6 gap-x-3 gap-y-0.5 mt-0.5 text-[11px] num text-muted">
                {quoteItems.map(it => (
                  <span key={it.k} className="flex gap-1 whitespace-nowrap">
                    <span className="text-muted/70">{it.k}</span>
                    <span className={it.tone ?? 'text-slate-300'}>{it.v}</span>
                  </span>
                ))}
              </div>
            </div>
            {/* 图表 */}
            <div className="h-[26vh] sm:h-[30vh] md:h-auto md:flex-1 min-h-0 relative shrink-0 md:shrink">
              {bars.length ? (
                <TradeChart period={period} bars={bars} marks={marks}
                            cost={holding?.cost ?? null} synthetic={synthetic}
                            resetKey={`${code}-${period}`} height="100%"
                            basePrice={quote?.prev_close ?? null} />
              ) : (
                <div className="h-full flex items-center justify-center text-xs text-muted">
                  该周期暂无数据，点「下一根」推进时间
                </div>
              )}
            </div>
          </section>

          {/* ===== 右：下单（桌面） ===== */}
          <aside className="hidden md:block w-[230px] shrink-0 border-l border-line overflow-auto text-xs">
            <OrderPanel
              saveId={saveId} code={code} name={curName}
              holding={holding} account={detail?.account}
              lastPx={lastPx} preopen={preopen}
              priceKey={`${code}:${bars.length}`}
              onPlaced={async () => { await refresh(); await loadAux(code) }} />
          </aside>

          {/* ===== 手机端：下单 / 表格 二选一 ===== */}
          <div className="md:hidden flex flex-col border-t border-line shrink-0">
            <div className="sticky top-0 z-10 bg-panel flex items-center gap-1 px-2 h-9 text-xs border-b border-line/60 shrink-0 overflow-x-auto">
              {([['order', '下单'], ['positions', `持仓 ${holdings.length}`],
                 ['orders', `挂单 ${orders.length}`], ['trades', '成交']] as [MobileTab, string][]).map(([k, label]) => (
                <button key={k}
                        onClick={() => {
                          setMobileTab(k)
                          if (k !== 'order') setBottom(k as BottomTab)
                        }}
                        className={`shrink-0 px-3 py-1.5 rounded-md text-[13px] ${mobileTab === k ? 'bg-line text-white' : 'text-muted'}`}>
                  {label}
                </button>
              ))}
            </div>
            <div className="overflow-visible">
              {mobileTab === 'order' ? (
                <OrderPanel
                  saveId={saveId} code={code} name={curName}
                  holding={holding} account={detail?.account}
                  lastPx={lastPx} preopen={preopen}
                  priceKey={`${code}:${bars.length}`}
                  onPlaced={async () => { await refresh(); await loadAux(code) }} />
              ) : tables}
            </div>
          </div>
        </div>

        {/* ===== 底部表格（仅桌面） ===== */}
        <div className="hidden md:flex shrink-0 h-40 border-t border-line flex-col">
          {bottomTabs}
          {tables}
        </div>
      </div>
    </Shell>
  )
}
