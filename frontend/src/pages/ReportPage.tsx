import { useEffect, useState } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { api, type Report } from '../lib/api'
import { NavChart } from '../components/Charts'

const money = (v: number) => v.toLocaleString('zh-CN', { minimumFractionDigits: 2, maximumFractionDigits: 2 })
const pct = (v: number) => (v >= 0 ? '+' : '') + v.toFixed(2) + '%'
const cls = (v: number) => (v > 0 ? 'text-up' : v < 0 ? 'text-down' : 'text-slate-300')

export default function ReportPage() {
  const { id } = useParams()
  const saveId = Number(id)
  const nav = useNavigate()
  const [report, setReport] = useState<Report | null>(null)
  const [err, setErr] = useState('')

  useEffect(() => {
    api.report(saveId).then(setReport).catch((e: any) => setErr(e.message))
  }, [saveId])

  async function settle() {
    if (!confirm('结算后存档不能再继续推进，确定？')) return
    try { setReport(await api.settle(saveId)) } catch (e: any) { setErr(e.message) }
  }

  if (err) return <div className="p-6 text-up text-sm">{err}</div>
  if (!report) return <div className="p-6 text-muted text-sm">加载中…</div>

  const s = report.summary
  const cards: [string, string, string][] = [
    ['总收益', pct(s.total_return), cls(s.total_return)],
    ['年化', pct(s.annual_return), cls(s.annual_return)],
    ['最大回撤', s.max_drawdown > 0 ? `-${s.max_drawdown.toFixed(2)}%` : '0.00%', s.max_drawdown > 0 ? 'text-down' : 'text-muted'],
    ['交易笔数', String(s.trade_count), ''],
    ['胜率', `${s.win_rate.toFixed(1)}%`, ''],
    ['盈亏比', s.profit_loss_ratio ? s.profit_loss_ratio.toFixed(2) : '—', ''],
    ['总手续费', money(s.total_fee), 'text-muted'],
    ['交易日', String(s.days), ''],
  ]

  return (
    <div className="max-w-4xl mx-auto p-3 sm:p-4 space-y-3 sm:space-y-4">
      <div className="flex items-center gap-3 flex-wrap">
        <button className="btn-ghost text-xs" onClick={() => nav(`/trade/${saveId}`)}>← 交易台</button>
        <div className="font-medium">{report.save.name}</div>
        <div className="text-xs text-muted num">{report.save.start} → {report.save.current}</div>
        <div className="flex-1" />
        {report.save.status === 'active' && (
          <button className="btn-ghost text-xs" onClick={settle}>结算本局</button>
        )}
        <div className="text-right">
          <div className="num font-bold">{money(s.nav)}</div>
          <div className={`text-xs num ${cls(s.total_return)}`}>{pct(s.total_return)}</div>
        </div>
      </div>

      <div className="grid grid-cols-2 sm:grid-cols-4 gap-2">
        {cards.map(([k, v, c]) => (
          <div key={k} className="card p-3">
            <div className="text-xs text-muted">{k}</div>
            <div className={`num text-lg font-semibold ${c}`}>{v}</div>
          </div>
        ))}
      </div>

      <div className="card p-3">
        <div className="font-medium text-sm mb-2">收益曲线（对比基准）</div>
        <NavChart nav={report.nav_series} bench={report.bench} />
      </div>

      <div className="card p-3">
        <div className="font-medium text-sm mb-2">已平仓交易（最近 200 笔）</div>
        {report.closed_trades.length === 0 ? (
          <div className="text-xs text-muted py-3">还没有完整买卖</div>
        ) : (
          <div className="overflow-auto -mx-3 px-3 sm:mx-0 sm:px-0">
            <table className="w-full text-xs num min-w-[640px]">
              <thead className="text-muted">
                <tr className="text-left">
                  <th className="py-1">代码</th><th>名称</th><th>买入</th><th>卖出</th><th>数量</th><th>买价</th><th>卖价</th><th>盈亏</th><th>收益率</th>
                </tr>
              </thead>
              <tbody>
                {report.closed_trades.slice(0, 200).map((t, i) => (
                  <tr key={i} className="border-t border-line/60">
                    <td className="py-1">{t.code}</td><td>{t.name}</td>
                    <td className="text-muted">{t.buy_ts.slice(5, 16)}</td>
                    <td className="text-muted">{t.sell_ts.slice(5, 16)}</td>
                    <td>{t.qty}</td><td>{t.buy_price.toFixed(2)}</td><td>{t.sell_price.toFixed(2)}</td>
                    <td className={cls(t.pnl)}>{t.pnl.toFixed(2)}</td>
                    <td className={cls(t.pnl)}>{pct(t.pnl_pct)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  )
}
