import { useCallback, useEffect, useState } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { api, type Holding, type TradeMark, type TradeRow } from '../lib/api'
import { Shell, cls, money, pct, useSaveDetail } from '../components/Shell'

export default function HoldingsPage() {
  const { id } = useParams()
  const saveId = Number(id)
  const nav = useNavigate()
  const { detail, err, setErr, refresh } = useSaveDetail(saveId)
  const [holdings, setHoldings] = useState<Holding[]>([])
  const [marks, setMarks] = useState<TradeMark[]>([])
  const [trades, setTrades] = useState<TradeRow[]>([])
  const [advancing, setAdvancing] = useState(false)

  const load = useCallback(async () => {
    try {
      const [m, t] = await Promise.all([api.marks(saveId), api.trades(saveId)])
      setHoldings(m.holdings)
      setMarks(m.marks)
      setTrades(t.trades)
    } catch (e: any) { setErr(e.message) }
  }, [saveId, setErr])

  useEffect(() => { load() }, [load])

  async function doAdvance() {
    setAdvancing(true)
    try { await api.advance(saveId); await refresh(); await load() }
    catch (e: any) { setErr(e.message) } finally { setAdvancing(false) }
  }

  const go = (code: string) => nav(`/trade/${saveId}?code=${code}&period=day`)
  const acct = detail?.account

  // 按股票汇总的已实现盈亏（用含费成本算）
  const realized: Record<string, { name: string; pnl: number; qty: number; buys: number; sells: number }> = {}
  for (const m of marks) {
    const k = m.code
    if (!realized[k]) realized[k] = { name: m.name, pnl: 0, qty: 0, buys: 0, sells: 0 }
    const r = realized[k]
    if (m.side === 'buy') { r.qty += m.qty; r.pnl -= m.eff_price * m.qty; r.buys += 1 }
    else { r.qty -= m.qty; r.pnl += m.eff_price * m.qty; r.sells += 1 }
  }
  const realizedRows = Object.entries(realized)
    .filter(([, v]) => v.qty === 0 && v.sells > 0)
    .map(([code, v]) => ({ code, ...v }))
    .sort((a, b) => b.pnl - a.pnl)

  const totalRealized = realizedRows.reduce((s, r) => s + r.pnl, 0)

  return (
    <Shell saveId={saveId} detail={detail} tab="holdings" onAdvance={doAdvance} advancing={advancing}>
      <div className="h-full overflow-auto p-2 space-y-2 text-xs">
        {err && <div className="text-up">{err}</div>}

        {/* 账户概览 */}
        {acct && (
          <div className="grid grid-cols-2 md:grid-cols-4 gap-1">
            {([
              ['总资产', money(acct.nav), ''],
              ['可用现金', money(acct.cash), ''],
              ['持仓市值', money(acct.market_value), ''],
              ['总盈亏', `${money(acct.pnl)} (${pct(acct.pnl_pct)})`, cls(acct.pnl)],
              ['今日盈亏', `${money(acct.today_pnl ?? 0)} (${pct(acct.today_pnl_pct ?? 0)})`, cls(acct.today_pnl ?? 0)],
              ['本月盈亏', `${money(acct.month_pnl ?? 0)} (${pct(acct.month_pnl_pct ?? 0)})`, cls(acct.month_pnl ?? 0)],
              ['持仓盈亏', `${money(acct.position_pnl ?? 0)} (${pct(acct.position_pnl_pct ?? 0)})`, cls(acct.position_pnl ?? 0)],
            ] as [string, string, string][]).map(([k, v, c]) => (
              <div key={k} className="card p-2">
                <div className="text-muted text-[10px]">{k}</div>
                <div className={`num text-sm ${c}`}>{v}</div>
              </div>
            ))}
          </div>
        )}

        {/* 当前持仓 */}
        <div className="card overflow-hidden">
          <div className="px-2 py-1 text-muted border-b border-line/60">当前持仓（{holdings.length}）</div>
          <div className="overflow-x-auto">
          <table className="w-full min-w-[520px]">
            <thead className="text-muted bg-panel/60">
              <tr>
                <th className="text-left px-2 py-1 font-normal">代码</th>
                <th className="text-left font-normal">名称</th>
                <th className="text-right font-normal">持仓</th>
                <th className="text-right font-normal">可卖</th>
                <th className="text-right font-normal">成本</th>
                <th className="text-right px-2 font-normal">操作</th>
              </tr>
            </thead>
            <tbody>
              {holdings.map(h => {
                const pos = acct?.positions?.find(p => p.code === h.code)
                return (
                  <tr key={h.code} className="border-t border-line/40 hover:bg-line/40 cursor-pointer"
                      onClick={() => go(h.code)}>
                    <td className="px-2 py-1 num text-muted">{h.code}</td>
                    <td>{h.name}</td>
                    <td className="text-right num">{h.qty}</td>
                    <td className={`text-right num ${h.avail_qty < h.qty ? 'text-muted' : ''}`}>{h.avail_qty}</td>
                    <td className="text-right num">{h.cost.toFixed(2)}</td>
                    <td className={`text-right px-2 num ${pos ? cls(pos.pnl) : ''}`}>
                      {pos ? `${money(pos.pnl)} (${pct(pos.pnl_pct)})` : '—'}
                    </td>
                  </tr>
                )
              })}
              {!holdings.length && <tr><td colSpan={6} className="px-2 py-4 text-muted">空仓</td></tr>}
            </tbody>
          </table>
          </div>
        </div>

        {/* 已实现盈亏 */}
        <div className="card overflow-hidden">
          <div className="px-2 py-1 border-b border-line/60 flex justify-between">
            <span className="text-muted">已平仓盈亏（含手续费，{realizedRows.length} 笔）</span>
            <span className={`num ${cls(totalRealized)}`}>{money(totalRealized)}</span>
          </div>
          <div className="overflow-x-auto">
          <table className="w-full min-w-[520px]">
            <thead className="text-muted bg-panel/60">
              <tr>
                <th className="text-left px-2 py-1 font-normal">代码</th>
                <th className="text-left font-normal">名称</th>
                <th className="text-right font-normal">买入次数</th>
                <th className="text-right font-normal">卖出次数</th>
                <th className="text-right px-2 font-normal">已实现盈亏</th>
              </tr>
            </thead>
            <tbody>
              {realizedRows.map(r => (
                <tr key={r.code} className="border-t border-line/40 hover:bg-line/40 cursor-pointer"
                    onClick={() => go(r.code)}>
                  <td className="px-2 py-1 num text-muted">{r.code}</td>
                  <td>{r.name}</td>
                  <td className="text-right num">{r.buys}</td>
                  <td className="text-right num">{r.sells}</td>
                  <td className={`text-right px-2 num ${cls(r.pnl)}`}>{money(r.pnl)}</td>
                </tr>
              ))}
              {!realizedRows.length && (
                <tr><td colSpan={5} className="px-2 py-4 text-muted">还没有完整平仓的交易</td></tr>
              )}
            </tbody>
          </table>
          </div>
        </div>

        {/* 成交明细 */}
        <div className="card overflow-hidden">
          <div className="px-2 py-1 text-muted border-b border-line/60">成交明细（最近 {trades.length}）</div>
          <div className="overflow-x-auto">
          <table className="w-full min-w-[520px]">
            <thead className="text-muted bg-panel/60">
              <tr>
                <th className="text-left px-2 py-1 font-normal">时间</th>
                <th className="text-left font-normal">代码</th>
                <th className="text-left font-normal">名称</th>
                <th className="font-normal">方向</th>
                <th className="text-right font-normal">成交价</th>
                <th className="text-right font-normal">数量</th>
                <th className="text-right px-2 font-normal">费用</th>
              </tr>
            </thead>
            <tbody>
              {trades.map(t => (
                <tr key={t.id} className="border-t border-line/40 hover:bg-line/40 cursor-pointer"
                    onClick={() => go(t.code)}>
                  <td className="px-2 py-1 num text-muted">{t.ts.slice(5, 16)}</td>
                  <td className="num">{t.code}</td>
                  <td>{t.name}</td>
                  <td className={t.side === 'buy' ? 'text-up' : 'text-down'}>
                    {t.side === 'buy' ? '买入' : '卖出'}
                  </td>
                  <td className="text-right num">{t.price.toFixed(2)}</td>
                  <td className="text-right num">{t.qty}</td>
                  <td className="text-right px-2 num text-muted">{t.fee.toFixed(2)}</td>
                </tr>
              ))}
              {!trades.length && <tr><td colSpan={7} className="px-2 py-4 text-muted">无成交</td></tr>}
            </tbody>
          </table>
          </div>
        </div>
      </div>
    </Shell>
  )
}
