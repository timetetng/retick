import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useParams, useSearchParams } from 'react-router-dom'
import { api, dlog, type ChartBar, type Holding, type OrderRow, type PoolRow, type Quote, type TradeMark, type TradeRow } from '../lib/api'
import { TradeChart } from '../components/Charts'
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
  const code = sp.get('code') || '600036'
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
  const [msg, setMsg] = useState('')
  const [q, setQ] = useState('')

  const [side, setSide] = useState<'buy' | 'sell'>('buy')
  const [orderType, setOrderType] = useState<'limit' | 'market' | 'stop' | 'profit'>('market')
  const [price, setPrice] = useState('')
  const [qty, setQty] = useState('100')
  const [condOpen, setCondOpen] = useState(false)
  const [condSide, setCondSide] = useState<'buy' | 'sell'>('sell')
  const [condUnit, setCondUnit] = useState<'price' | 'pct'>('price')
  const [condDir, setCondDir] = useState<'le' | 'ge'>('le')
  const [condVal, setCondVal] = useState('')
  const [condExec, setCondExec] = useState<'market' | 'limit'>('market')
  const [condExecPrice, setCondExecPrice] = useState('')
  const [condQty, setCondQty] = useState('100')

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
  // 首次进入（URL 未带 code）时选池子第一只，避免选到不在池里的股票
  useEffect(() => {
    if (!pool.length || !sp.get('code')) return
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

  const priceFor = useRef('')
  useEffect(() => {
    if (!cur) return
    if (period === 'intraday' || period === 'intraday5') return
    // 同一只、同一价位就不重填；切股票时强制按新票现价重填
    const key = `${code}:${bars.length}`
    if (priceFor.current === key && price) return
    const p = Number(cur.close)
    if (p > 0) { setPrice(p.toFixed(2)); priceFor.current = key }
  }, [cur, code, bars.length, period, price])

  // 切股票时价格/行情快照重置
  useEffect(() => {
    setPrice(''); setMsg('')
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
          setMsg('本局已走完区间，自动结算')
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

  /** 点按钮：校验后直接下单（不再弹确认框，行简嫌碍事） */
  function submit() {
    setMsg('')
    let sendQty = Number(qty) || 0
    if (side === 'sell') {
      const posNow = detail?.account?.positions?.find(p => p.code === code)
      const avail = posNow ? posNow.avail_qty : (holding?.avail_qty ?? 0)
      if (sendQty > avail) {
        sendQty = Math.floor(avail / 100) * 100
        setQty(sendQty > 0 ? String(sendQty) : '')
        if (sendQty <= 0) { setMsg('可卖数量为 0，无法卖出'); return }
        setMsg(`已按可卖数量调整为 ${sendQty} 股`)
      }
    }
    if (sendQty <= 0) { setMsg('数量不对'); return }
    const body: any = { code, side, order_type: orderType, qty: sendQty }
    if (orderType !== 'market') {
      const p = Number(price)
      if (!(p > 0)) { setMsg('请填委托价'); return }
      body.price = p
    }
    void doSubmit(body)
  }

  async function doSubmit(body: any) {
    try {
      const r = await api.order(saveId, body)
      setMsg(`已挂 #${r.order_id}${r.frozen ? `，冻结 ${money(r.frozen)}` : ''}`)
      await refresh(); await loadAux(code)
    } catch (e: any) { setMsg(e.message) }
  }

  // 按可用资金/可卖数量算最接近的整手数量（费用精确算，避免刚好差几块钱挂不上）
  function qtyByFrac(frac: number, opts?: { sell?: boolean; px?: number }) {
    const sell = opts?.sell ?? side === 'sell'
    if (sell) {
      // 只用「可卖」这一个口径：账户快照最新优先，marks 的持仓是缓存可能过期。
      // 绝不能用 qty 兜底，否则 T+1 当天会填出超过可卖的数量，卖单被拒。
      const posNow = detail?.account?.positions?.find(p => p.code === code)
      const avail = posNow ? posNow.avail_qty : (holding?.avail_qty ?? 0)
      if (avail < 100) return 0
      if (frac >= 1) return Math.floor(avail / 100) * 100
      return Math.floor((avail * frac) / 100) * 100
    }
    const poolLast = pool.find(p => p.code === code)?.last ?? 0
    // 市价单没有委托价：必须用现价。否则会用到上一只股票残留的 price（全仓算少）
    const ref = orderType === 'market'
      ? (Number(poolLast) || lastPx || 0)
      : (Number(price) || lastPx || Number(poolLast) || 0)
    const px = opts?.px ?? ref
    const cash = detail?.account?.cash ?? 0   // 已扣冻结，就是可用
    if (!px || px <= 0 || cash <= 0) return 0
    const budget = cash * frac
    // 佣金 0.025%（最低 5）+ 过户费 0.001%
    const cost = (n: number) => {
      const amt = px * n
      return amt + Math.max(5, amt * 0.00025) + amt * 0.00001
    }
    let n = Math.floor(budget / (px * 100 * 1.00026)) * 100
    while (n > 0 && cost(n) > budget + 1e-6) n -= 100
    return Math.max(0, n)
  }

  function quickRow(set: (v: string) => void, opts?: { sell?: boolean; px?: number }) {
    return (
      <div className="grid grid-cols-4 gap-1">
        {([['1/4', 0.25], ['1/3', 1 / 3], ['1/2', 0.5], ['全仓', 1]] as [string, number][]).map(([label, f]) => (
          <button key={label} type="button"
                  onClick={() => {
                    const n = qtyByFrac(f, opts)
                    set(n > 0 ? String(n) : '')
                    if (n <= 0 && (opts?.sell ?? side === 'sell')) {
                      const posNow = detail?.account?.positions?.find(p => p.code === code)
                      const total = posNow?.qty ?? holding?.qty ?? 0
                      setMsg(total > 0
                        ? `今天买入的 ${total} 股 T+1，次日才能卖`
                        : '当前没有可卖持仓')
                    } else { setMsg('') }
                  }}
                  className="py-1 rounded bg-line/50 text-[10px] text-muted hover:text-slate-200">{label}</button>
        ))}
      </div>
    )
  }

  async function submitCond() {
    setMsg('')
    const v = Number(condVal)
    if (!(v > 0)) { setMsg('请填触发值'); return }
    try {
      const r = await api.order(saveId, {
        code, side: condSide, order_type: 'trigger', qty: Number(condQty),
        price: null,
        trigger_kind: `${condUnit === 'price' ? 'price' : 'pct'}_${condDir}`,
        trigger_value: v,
        exec_kind: condExec,
        exec_price: condExec === 'limit' ? Number(condExecPrice) || null : null,
      })
      setMsg(`条件单已挂 #${r.order_id}${r.frozen ? `，冻结 ${money(r.frozen)}` : ''}`)
      setCondOpen(false); await refresh()
    } catch (e: any) { setMsg(e.message) }
  }

  async function cancel(oid: number) {
    try { await api.cancel(saveId, oid); await refresh() } catch (e: any) { setMsg(e.message) }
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

  // ---------- 下单面板 ----------
  const orderPanel = (
    <div className="p-2 space-y-1.5">
      <div className="grid grid-cols-2 gap-1">
        <button onClick={() => setSide('buy')}
                className={`py-1.5 rounded text-xs ${side === 'buy' ? 'bg-up text-white' : 'bg-line/60 text-muted'}`}>买入</button>
        <button onClick={() => setSide('sell')}
                className={`py-1.5 rounded text-xs ${side === 'sell' ? 'bg-down text-black' : 'bg-line/60 text-muted'}`}>卖出</button>
      </div>
      <div className="grid grid-cols-3 gap-1">
        {([['market', '市价'], ['limit', '限价'], ['cond', '条件']] as const).map(([k, label]) => (
          <button key={k}
                  onClick={() => {
                    if (k === 'cond') {
                      setCondSide(side); setCondUnit('price'); setCondDir('le')
                      setCondVal(''); setCondExec('market'); setCondExecPrice('')
                      setCondOpen(true); return
                    }
                    setOrderType(k as any)
                  }}
                  className={`py-1 rounded text-xs ${orderType === k ? 'bg-accent text-white' : 'bg-line/60 text-muted'}`}>
            {label}
          </button>
        ))}
      </div>
      <label className="block">
        <span className="label">数量（100 的倍数）</span>
        <input className="input num !py-1 !text-xs" inputMode="numeric"
               value={qty} onChange={e => setQty(e.target.value)} />
      </label>
      {orderType !== 'market' && (
        <label className="block">
          <span className="label">委托价（默认现价，可改）</span>
          <input className="input num !py-1 !text-xs" inputMode="decimal"
                 value={price} onChange={e => setPrice(e.target.value)} />
        </label>
      )}
      <div className="grid grid-cols-4 gap-1">
        {[100, 500, 1000, 2000].map(n => (
          <button key={n} onClick={() => setQty(String(n))}
                  className="py-1 rounded bg-line/50 text-[10px] text-muted hover:text-slate-200">{n}</button>
        ))}
      </div>
      {quickRow(setQty, { sell: side === 'sell' })}
      <button onClick={submit}
              className={`w-full py-2 rounded text-xs font-medium ${side === 'buy' ? 'bg-up text-white' : 'bg-down text-black'}`}>
        {side === 'buy' ? '买入' : '卖出'} {code}
      </button>
      {msg && <div className="text-[11px] text-accent break-all">{msg}</div>}
      {holding && (
        <div className="text-[11px] text-muted num">
          持仓 {holding.qty} · 可卖 {holding.avail_qty} · 成本 {holding.cost.toFixed(2)}
        </div>
      )}
      {preopen && <div className="text-[11px] text-muted">未开盘：只能挂限价单</div>}
      {detail?.account && (
        <div className="pt-2 mt-1 border-t border-line space-y-0.5 text-[11px]">
          {([
            ['总资产', money(detail.account.nav), ''],
            ['可用', money(detail.account.cash), ''],
            ['冻结', money(detail.account.frozen_cash), ''],
            ['市值', money(detail.account.market_value), ''],
            ['总盈亏', `${money(detail.account.pnl)} (${pct(detail.account.pnl_pct)})`, cls(detail.account.pnl)],
            ['今日盈亏', `${money(detail.account.today_pnl ?? 0)} (${pct(detail.account.today_pnl_pct ?? 0)})`, cls(detail.account.today_pnl ?? 0)],
            ['本月盈亏', `${money(detail.account.month_pnl ?? 0)} (${pct(detail.account.month_pnl_pct ?? 0)})`, cls(detail.account.month_pnl ?? 0)],
            ['持仓盈亏', `${money(detail.account.position_pnl ?? 0)} (${pct(detail.account.position_pnl_pct ?? 0)})`, cls(detail.account.position_pnl ?? 0)],
          ] as [string, string, string][]).map(([k, v, c]) => (
            <div key={k} className="flex justify-between">
              <span className="text-muted">{k}</span>
              <span className={`num ${c}`}>{v}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  )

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
            {orderPanel}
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
              {mobileTab === 'order' ? orderPanel : tables}
            </div>
          </div>
        </div>

        {/* ===== 底部表格（仅桌面） ===== */}
        <div className="hidden md:flex shrink-0 h-40 border-t border-line flex-col">
          {bottomTabs}
          {tables}
        </div>
      </div>

      {condOpen && (
        <div className="fixed inset-0 bg-black/60 flex items-center justify-center z-50 p-4"
             onClick={() => setCondOpen(false)}>
          <div className="card p-4 w-full max-w-xs space-y-2 text-xs max-h-[90vh] overflow-y-auto"
               onClick={e => e.stopPropagation()}>
            <div className="font-medium text-sm">条件单 · {code} {curName}</div>

            <div className="grid grid-cols-2 gap-1">
              <button onClick={() => setCondSide('buy')}
                      className={`py-1.5 rounded ${condSide === 'buy' ? 'bg-up text-white' : 'bg-line/60 text-muted'}`}>条件买入</button>
              <button onClick={() => setCondSide('sell')}
                      className={`py-1.5 rounded ${condSide === 'sell' ? 'bg-down text-black' : 'bg-line/60 text-muted'}`}>条件卖出</button>
            </div>

            <div>
              <span className="label">触发条件</span>
              <div className="grid grid-cols-2 gap-1">
                {([['price', '按价格'], ['pct', '按涨跌幅']] as const).map(([u, l]) => (
                  <button key={u} onClick={() => setCondUnit(u)}
                          className={`py-1 rounded ${condUnit === u ? 'bg-accent text-white' : 'bg-line/60 text-muted'}`}>{l}</button>
                ))}
              </div>
              <div className="grid grid-cols-2 gap-1 mt-1">
                {([['le', condUnit === 'price' ? '跌到价 ≤' : '跌幅 ≥ %'],
                   ['ge', condUnit === 'price' ? '涨到价 ≥' : '涨幅 ≥ %']] as const).map(([d, l]) => (
                  <button key={d} onClick={() => setCondDir(d)}
                          className={`py-1 rounded ${condDir === d ? 'bg-accent text-white' : 'bg-line/60 text-muted'}`}>{l}</button>
                ))}
              </div>
              <input className="input num !py-1 !text-xs mt-1" inputMode="decimal" value={condVal}
                     onChange={e => setCondVal(e.target.value)}
                     placeholder={condUnit === 'price'
                       ? (cur ? `如 ${Number(cur.close).toFixed(2)}` : '触发价')
                       : '如 2 表示 2%'} />
              <div className="text-[10px] text-muted mt-0.5">
                {condUnit === 'price'
                  ? (condDir === 'le' ? '5 分钟最低价触及即触发' : '5 分钟最高价触及即触发')
                  : '相对昨收的涨跌幅'}
              </div>
            </div>

            <div>
              <span className="label">触发后怎么成交</span>
              <div className="grid grid-cols-2 gap-1">
                {([['market', '市价'], ['limit', '限价']] as const).map(([k, l]) => (
                  <button key={k} onClick={() => setCondExec(k)}
                          className={`py-1 rounded ${condExec === k ? 'bg-accent text-white' : 'bg-line/60 text-muted'}`}>{l}</button>
                ))}
              </div>
              {condExec === 'limit' && (
                <input className="input num !py-1 !text-xs mt-1" inputMode="decimal" value={condExecPrice}
                       onChange={e => setCondExecPrice(e.target.value)} placeholder="限价委托价" />
              )}
            </div>

            <label className="block">
              <span className="label">数量</span>
              <div className="grid grid-cols-4 gap-1">
                {[100, 200, 500, 1000].map(n => (
                  <button key={n} onClick={() => setCondQty(String(n))}
                          className="py-1 rounded bg-line/50 text-[10px] text-muted">{n}</button>
                ))}
              </div>
              <input className="input num !py-1 !text-xs mt-1" inputMode="numeric" value={condQty}
                     onChange={e => setCondQty(e.target.value)} />
            </label>
            {quickRow(setCondQty, { sell: condSide === 'sell' })}
            <div className="text-[10px] text-muted num">
              {condSide === 'sell'
                ? `持仓 ${holding?.qty ?? 0} · 可卖 ${holding?.avail_qty ?? 0}`
                : `可用 ${money(detail?.account?.cash ?? 0)}`}
            </div>

            <div className="flex gap-2 pt-1">
              <button className="btn-ghost flex-1 !py-1.5" onClick={() => setCondOpen(false)}>取消</button>
              <button className="btn-primary flex-1 !py-1.5" onClick={submitCond}>挂出</button>
            </div>
          </div>
        </div>
      )}
    </Shell>
  )
}
