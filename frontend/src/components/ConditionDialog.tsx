import { useState } from 'react'
import type { OrderBody } from '../lib/api'
import { money } from './Shell'

interface Props {
  code: string
  name: string
  curClose?: number | null
  holdQty?: number
  holdAvail?: number
  cash?: number
  defaultSide?: 'buy' | 'sell'
  onCancel: () => void
  onSubmit: (body: OrderBody) => Promise<void> | void
}

/** 条件单弹窗：触发器（价格/涨跌幅 × 涨破/跌破） + 动作（市价/限价） */
export default function ConditionDialog({
  code, name, curClose, holdQty = 0, holdAvail = 0, cash = 0,
  defaultSide = 'sell', onCancel, onSubmit,
}: Props) {
  const [side, setSide] = useState<'buy' | 'sell'>(defaultSide)
  const [unit, setUnit] = useState<'price' | 'pct'>('price')
  const [dir, setDir] = useState<'le' | 'ge'>('le')
  const [val, setVal] = useState('')
  const [exec, setExec] = useState<'market' | 'limit'>('market')
  const [execPrice, setExecPrice] = useState('')
  const [qty, setQty] = useState('100')
  const [busy, setBusy] = useState(false)
  const [msg, setMsg] = useState('')

  function quick(frac: number) {
    if (side === 'sell') {
      const n = Math.floor((holdAvail * frac) / 100) * 100
      setQty(n > 0 ? String(n) : '')
      if (n <= 0) setMsg(holdQty > 0 ? `今天买入的 ${holdQty} 股 T+1，次日才能卖` : '当前没有可卖持仓')
    } else {
      const px = Number(val) || curClose || 0
      if (!px) { setMsg('先填触发价'); return }
      const cost = (k: number) => {
        const amt = px * k
        return amt + Math.max(5, amt * 0.00025) + amt * 0.00001
      }
      let n = Math.floor((cash * frac) / (px * 100 * 1.00026)) * 100
      while (n > 0 && cost(n) > cash * frac + 1e-6) n -= 100
      setQty(n > 0 ? String(n) : '')
    }
  }

  async function go() {
    setMsg('')
    const v = Number(val)
    if (!(v > 0)) { setMsg('请填触发值'); return }
    if (exec === 'limit' && !(Number(execPrice) > 0)) { setMsg('限价执行要填委托价'); return }
    if (!(Number(qty) > 0)) { setMsg('数量不对'); return }
    setBusy(true)
    try {
      await onSubmit({
        code, side, order_type: 'trigger', qty: Number(qty), price: null,
        trigger_kind: `${unit}_${dir}`, trigger_value: v,
        exec_kind: exec, exec_price: exec === 'limit' ? Number(execPrice) : null,
      })
    } catch (e: any) { setMsg(e.message) } finally { setBusy(false) }
  }

  return (
    <div className="fixed inset-0 bg-black/60 flex items-center justify-center z-50 p-4"
         onClick={onCancel}>
      <div className="card p-4 w-full max-w-xs space-y-2 text-xs max-h-[90vh] overflow-y-auto"
           onClick={e => e.stopPropagation()}>
        <div className="font-medium text-sm">条件单 · {code} {name}</div>

        <div className="grid grid-cols-2 gap-1">
          <button onClick={() => setSide('buy')}
                  className={`py-1.5 rounded ${side === 'buy' ? 'bg-up text-white' : 'bg-line/60 text-muted'}`}>条件买入</button>
          <button onClick={() => setSide('sell')}
                  className={`py-1.5 rounded ${side === 'sell' ? 'bg-down text-black' : 'bg-line/60 text-muted'}`}>条件卖出</button>
        </div>

        <div>
          <span className="label">触发条件</span>
          <div className="grid grid-cols-2 gap-1">
            {([['price', '按价格'], ['pct', '按涨跌幅']] as const).map(([u, l]) => (
              <button key={u} onClick={() => setUnit(u)}
                      className={`py-1 rounded ${unit === u ? 'bg-accent text-white' : 'bg-line/60 text-muted'}`}>{l}</button>
            ))}
          </div>
          <div className="grid grid-cols-2 gap-1 mt-1">
            {([['le', unit === 'price' ? '跌到价 ≤' : '跌幅 ≥ %'],
               ['ge', unit === 'price' ? '涨到价 ≥' : '涨幅 ≥ %']] as const).map(([d, l]) => (
              <button key={d} onClick={() => setDir(d)}
                      className={`py-1 rounded ${dir === d ? 'bg-accent text-white' : 'bg-line/60 text-muted'}`}>{l}</button>
            ))}
          </div>
          <input className="input num !py-1 !text-xs mt-1" inputMode="decimal" value={val}
                 onChange={e => setVal(e.target.value)}
                 placeholder={unit === 'price'
                   ? (curClose ? `如 ${curClose.toFixed(2)}` : '触发价')
                   : '如 2 表示 2%'} />
          <div className="text-[10px] text-muted mt-0.5">
            {unit === 'price'
              ? (dir === 'le' ? '5 分钟最低价触及即触发' : '5 分钟最高价触及即触发')
              : '相对昨收的涨跌幅'}
          </div>
        </div>

        <div>
          <span className="label">触发后怎么成交</span>
          <div className="grid grid-cols-2 gap-1">
            {([['market', '市价'], ['limit', '限价']] as const).map(([k, l]) => (
              <button key={k} onClick={() => setExec(k)}
                      className={`py-1 rounded ${exec === k ? 'bg-accent text-white' : 'bg-line/60 text-muted'}`}>{l}</button>
            ))}
          </div>
          {exec === 'limit' && (
            <input className="input num !py-1 !text-xs mt-1" inputMode="decimal" value={execPrice}
                   onChange={e => setExecPrice(e.target.value)} placeholder="限价委托价" />
          )}
        </div>

        <label className="block">
          <span className="label">数量</span>
          <div className="grid grid-cols-4 gap-1">
            {[100, 200, 500, 1000].map(n => (
              <button key={n} onClick={() => setQty(String(n))}
                      className="py-1 rounded bg-line/50 text-[10px] text-muted">{n}</button>
            ))}
          </div>
          <input className="input num !py-1 !text-xs mt-1" inputMode="numeric" value={qty}
                 onChange={e => setQty(e.target.value)} />
        </label>
        <div className="grid grid-cols-4 gap-1">
          {([['1/4', 0.25], ['1/3', 1 / 3], ['1/2', 0.5], ['全仓', 1]] as [string, number][]).map(([l, f]) => (
            <button key={l} onClick={() => quick(f)}
                    className="py-1 rounded bg-line/50 text-[10px] text-muted">{l}</button>
          ))}
        </div>

        <div className="text-[10px] text-muted num">
          {side === 'sell'
            ? `持仓 ${holdQty} · 可卖 ${holdAvail}`
            : `可用 ${money(cash)}`}
        </div>
        {msg && <div className="text-[11px] text-accent break-all">{msg}</div>}

        <div className="flex gap-2 pt-1">
          <button className="btn-ghost flex-1 !py-1.5" onClick={onCancel}>取消</button>
          <button className="btn-primary flex-1 !py-1.5" disabled={busy} onClick={go}>挂出</button>
        </div>
      </div>
    </div>
  )
}
