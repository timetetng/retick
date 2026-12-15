import { useEffect, useRef, useState } from 'react'
import { api, type Account, type Holding } from '../lib/api'
import { cls, money, pct } from './Shell'

export interface OrderPanelProps {
  saveId: number
  code: string
  name?: string
  holding?: Holding | null
  account?: Account | null
  lastPx: number
  preopen?: boolean
  /** 现价/最后一根变化时的 key（用来重填委托价，同一价位不重填） */
  priceKey?: string
  /** 打开时的默认方向 */
  defaultSide?: 'buy' | 'sell'
  /** 刚下单成功：调用方刷新数据 */
  onPlaced?: () => void | Promise<void>
  /** 下单成功/失败的消息回调（弹窗里用来决定是否自动关闭） */
  onMessage?: (msg: string, ok: boolean) => void
}

/**
 * 下单面板：买卖 + 市价/限价/条件单 + 快捷仓位。
 * 交易页侧栏和自选页弹窗共用，逻辑只在这里维护一份。
 */
export default function OrderPanel({
  saveId, code, name, holding, account, lastPx, preopen,
  priceKey, defaultSide = 'buy', onPlaced, onMessage,
}: OrderPanelProps) {
  const [side, setSide] = useState<'buy' | 'sell'>(defaultSide)
  const [orderType, setOrderType] = useState<'limit' | 'market' | 'stop' | 'profit'>('market')
  const [price, setPrice] = useState('')
  const [qty, setQty] = useState('100')
  const [msg, setMsg] = useState('')
  const [condOpen, setCondOpen] = useState(false)
  const [condSide, setCondSide] = useState<'buy' | 'sell'>('buy')
  const [condUnit, setCondUnit] = useState<'price' | 'pct'>('price')
  const [condDir, setCondDir] = useState<'le' | 'ge'>('le')
  const [condVal, setCondVal] = useState('')
  const [condExec, setCondExec] = useState<'market' | 'limit'>('market')
  const [condExecPrice, setCondExecPrice] = useState('')
  const [condQty, setCondQty] = useState('100')
  const [condMsg, setCondMsg] = useState('')

  const priceFor = useRef('')
  useEffect(() => {
    if (!(lastPx > 0)) return
    const key = priceKey ?? code
    if (priceFor.current === key && price) return
    setPrice(lastPx.toFixed(2))
    priceFor.current = key
  }, [lastPx, priceKey, code, price])

  useEffect(() => {
    setPrice(''); setMsg(''); priceFor.current = ''
    setSide(defaultSide)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [code, saveId, defaultSide])

  function say(m: string, ok = false) {
    setMsg(m); onMessage?.(m, ok)
  }

  function submit() {
    setMsg('')
    let sendQty = Number(qty) || 0
    if (side === 'sell') {
      const posNow = account?.positions?.find(p => p.code === code)
      const avail = posNow ? posNow.avail_qty : (holding?.avail_qty ?? 0)
      if (sendQty > avail) {
        sendQty = Math.floor(avail / 100) * 100
        setQty(sendQty > 0 ? String(sendQty) : '')
        if (sendQty <= 0) { say('可卖数量为 0，无法卖出'); return }
        setMsg(`已按可卖数量调整为 ${sendQty} 股`)
      }
    }
    if (sendQty <= 0) { say('数量不对'); return }
    const body: any = { code, side, order_type: orderType, qty: sendQty }
    if (orderType !== 'market') {
      const p = Number(price)
      if (!(p > 0)) { say('请填委托价'); return }
      body.price = p
    }
    void doSubmit(body)
  }

  async function doSubmit(body: any) {
    try {
      const r = await api.order(saveId, body)
      say(`已挂 #${r.order_id}${r.frozen ? `，冻结 ${money(r.frozen)}` : ''}`, true)
      await onPlaced?.()
    } catch (e: any) { say(e.message) }
  }

  function qtyByFrac(frac: number, opts?: { sell?: boolean }) {
    const sell = opts?.sell ?? side === 'sell'
    if (sell) {
      const posNow = account?.positions?.find(p => p.code === code)
      const avail = posNow ? posNow.avail_qty : (holding?.avail_qty ?? 0)
      if (avail < 100) return 0
      if (frac >= 1) return Math.floor(avail / 100) * 100
      return Math.floor((avail * frac) / 100) * 100
    }
    const ref = orderType === 'market' ? (lastPx || 0) : (Number(price) || lastPx || 0)
    const px = ref
    const cash = account?.cash ?? 0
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

  function quickRow(set: (v: string) => void, opts?: { sell?: boolean; report?: (m: string) => void }) {
    const report = opts?.report ?? ((m: string) => setMsg(m))
    return (
      <div className="grid grid-cols-4 gap-1">
        {([['1/4', 0.25], ['1/3', 1 / 3], ['1/2', 0.5], ['全仓', 1]] as [string, number][]).map(([label, f]) => (
          <button key={label} type="button"
                  onClick={() => {
                    const n = qtyByFrac(f, opts)
                    set(n > 0 ? String(n) : '')
                    if (n <= 0 && (opts?.sell ?? side === 'sell')) {
                      const posNow = account?.positions?.find(p => p.code === code)
                      const total = posNow?.qty ?? holding?.qty ?? 0
                      report(total > 0
                        ? `今天买入的 ${total} 股 T+1，次日才能卖`
                        : '当前没有可卖持仓')
                    } else { report('') }
                  }}
                  className="py-1 rounded bg-line/50 text-[10px] text-muted hover:text-slate-200">{label}</button>
        ))}
      </div>
    )
  }

  async function submitCond() {
    setCondMsg('')
    const v = Number(condVal)
    if (!(v > 0)) { setCondMsg('请填触发值'); return }
    try {
      const r = await api.order(saveId, {
        code, side: condSide, order_type: 'trigger', qty: Number(condQty),
        price: null,
        trigger_kind: `${condUnit === 'price' ? 'price' : 'pct'}_${condDir}`,
        trigger_value: v,
        exec_kind: condExec,
        exec_price: condExec === 'limit' ? Number(condExecPrice) || null : null,
      })
      setCondMsg(`条件单已挂 #${r.order_id}${r.frozen ? `，冻结 ${money(r.frozen)}` : ''}`)
      setMsg(`条件单已挂 #${r.order_id}`)
      setCondOpen(false)
      await onPlaced?.()
    } catch (e: any) { setCondMsg(e.message) }
  }

  const curPrice = lastPx > 0 ? lastPx : (Number(price) || 0)

  return (
    <>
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
                        setCondVal(''); setCondExec('market'); setCondExecPrice(''); setCondMsg('')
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
        {account && (
          <div className="pt-2 mt-1 border-t border-line space-y-0.5 text-[11px]">
            {([
              ['总资产', money(account.nav), ''],
              ['可用', money(account.cash), ''],
              ['冻结', money(account.frozen_cash), ''],
              ['市值', money(account.market_value), ''],
              ['总盈亏', `${money(account.pnl)} (${pct(account.pnl_pct)})`, cls(account.pnl)],
              ['今日盈亏', `${money(account.today_pnl ?? 0)} (${pct(account.today_pnl_pct ?? 0)})`, cls(account.today_pnl ?? 0)],
              ['本月盈亏', `${money(account.month_pnl ?? 0)} (${pct(account.month_pnl_pct ?? 0)})`, cls(account.month_pnl ?? 0)],
              ['持仓盈亏', `${money(account.position_pnl ?? 0)} (${pct(account.position_pnl_pct ?? 0)})`, cls(account.position_pnl ?? 0)],
            ] as [string, string, string][]).map(([k, v, c]) => (
              <div key={k} className="flex justify-between">
                <span className="text-muted">{k}</span>
                <span className={`num ${c}`}>{v}</span>
              </div>
            ))}
          </div>
        )}
      </div>

      {condOpen && (
        <div className="fixed inset-0 bg-black/60 flex items-center justify-center z-50 p-4"
             onClick={() => setCondOpen(false)}>
          <div className="card p-4 w-full max-w-xs space-y-2 text-xs max-h-[90vh] overflow-y-auto"
               onClick={e => e.stopPropagation()}>
            <div className="font-medium text-sm">条件单 · {code} {name || ''}</div>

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
                       ? (curPrice ? `如 ${curPrice.toFixed(2)}` : '触发价')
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
            {quickRow(setCondQty, { sell: condSide === 'sell', report: setCondMsg })}
            <div className="text-[10px] text-muted num">
              {condSide === 'sell'
                ? `持仓 ${holding?.qty ?? 0} · 可卖 ${holding?.avail_qty ?? 0}`
                : `可用 ${money(account?.cash ?? 0)}`}
            </div>
            {condMsg && <div className="text-[11px] text-accent break-all">{condMsg}</div>}

            <div className="flex gap-2 pt-1">
              <button className="btn-ghost flex-1 !py-1.5" onClick={() => setCondOpen(false)}>取消</button>
              <button className="btn-primary flex-1 !py-1.5" onClick={submitCond}>挂出</button>
            </div>
          </div>
        </div>
      )}
    </>
  )
}
