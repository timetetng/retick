import { useCallback, useEffect, useMemo, useState } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { api, type ChartBar, type Holding, type Quote, type WatchItem } from '../lib/api'
import OrderPanel from '../components/OrderPanel'
import { Shell, cls, pct, useSaveDetail } from '../components/Shell'

/** 轻量 SVG 分时线：自选列表一屏好几行，不能用 echarts 逐行挂 */
function Sparkline({ bars, prevClose, height = 46 }: { bars: ChartBar[]; prevClose?: number | null; height?: number }) {
  const pts = useMemo(() => {
    const out: number[] = []
    for (const b of bars) {
      if ((b as any).blank || b.close == null) break
      out.push(Number(b.close))
    }
    return out
  }, [bars])
  const w = 120
  const h = height
  if (pts.length < 2) {
    return <div className="flex items-center justify-center text-[10px] text-muted" style={{ width: w, height: h }}>—</div>
  }
  const base = prevClose && prevClose > 0 ? prevClose : pts[0]
  let lo = Math.min(base, ...pts)
  let hi = Math.max(base, ...pts)
  if (hi - lo < 1e-9) { hi = lo + 0.01 }
  const pad = (hi - lo) * 0.08
  lo -= pad; hi += pad
  const x = (i: number) => (i / (pts.length - 1)) * (w - 2) + 1
  const y = (v: number) => h - ((v - lo) / (hi - lo)) * (h - 2) - 1
  const line = pts.map((v, i) => `${i ? 'L' : 'M'}${x(i).toFixed(1)},${y(v).toFixed(1)}`).join(' ')
  const up = pts[pts.length - 1] >= base
  const color = up ? '#ff4d4f' : '#00c48c'
  const yBase = y(base)
  return (
    <svg width={w} height={h} viewBox={`0 0 ${w} ${h}`} className="block">
      <line x1={0} x2={w} y1={yBase} y2={yBase} stroke="#2a3444" strokeWidth={0.6} strokeDasharray="2 2" />
      <path d={line} fill="none" stroke={color} strokeWidth={1.2} />
    </svg>
  )
}

export default function WatchPage() {
  const { id } = useParams()
  const saveId = Number(id)
  const nav = useNavigate()
  const { detail, err, setErr, refresh } = useSaveDetail(saveId)
  const [list, setList] = useState<WatchItem[]>([])
  const [advancing, setAdvancing] = useState(false)
  const [modal, setModal] = useState<{ item: WatchItem; side: 'buy' | 'sell' } | null>(null)
  const [holdings, setHoldings] = useState<Holding[]>([])

  const load = useCallback(async () => {
    try {
      const [w, m] = await Promise.all([api.watch(saveId), api.marks(saveId)])
      setList(w.watch)
      setHoldings(m.holdings)
    } catch (e: any) { setErr(e.message) }
  }, [saveId, setErr])

  useEffect(() => { load() }, [load])

  async function doAdvance() {
    setAdvancing(true)
    try { await api.advance(saveId); await refresh(); await load() }
    catch (e: any) { setErr(e.message) } finally { setAdvancing(false) }
  }

  async function removeWatch(code: string) {
    try { await api.removeWatch(saveId, code); await load() }
    catch (e: any) { setErr(e.message) }
  }

  const go = (code: string) => nav(`/trade/${saveId}?code=${code}`)

  const modalHolding = modal ? holdings.find(h => h.code === modal.item.code) : undefined
  const modalLast = modal ? (modal.item.quote?.last ?? 0) : 0

  return (
    <Shell saveId={saveId} detail={detail} tab="watch" onAdvance={doAdvance} advancing={advancing}>
      <div className="h-full overflow-auto p-2 space-y-2 text-xs">
        {err && <div className="text-up">{err}</div>}

        {!list.length ? (
          <div className="card p-4 text-center text-muted space-y-1">
            <div>还没有自选股</div>
            <div className="text-[11px]">在交易页行情条点「☆ 加自选」把股票收进来</div>
          </div>
        ) : (
          <div className="grid grid-cols-1 xl:grid-cols-2 gap-1.5">
            {list.map(it => {
              const q: Quote | null = it.quote
              const last = q?.last ?? null
              const chgPct = q?.chg_pct ?? null
              const hold = holdings.find(h => h.code === it.code)
              return (
                <div key={it.code} className="card p-2 flex items-center gap-2 min-w-0">
                  <button onClick={() => go(it.code)} className="text-left min-w-0 w-[6.5rem] shrink-0">
                    <div className="truncate text-slate-200">{it.name || it.code}</div>
                    <div className="num text-[10px] text-muted">{it.code}{hold ? ` · 持 ${hold.qty}` : ''}</div>
                  </button>
                  <button onClick={() => go(it.code)} title="看盘"
                          className="shrink-0 rounded overflow-hidden border border-line/50 hover:border-accent/60">
                    <Sparkline bars={it.bars} prevClose={q?.prev_close} />
                  </button>
                  <div className="flex-1 min-w-0 text-right">
                    <div className={`num text-sm font-medium ${cls(chgPct ?? 0)}`}>
                      {last != null ? last.toFixed(2) : '—'}
                    </div>
                    <div className={`num text-[11px] ${cls(chgPct ?? 0)}`}>
                      {q?.chg != null ? `${q.chg >= 0 ? '+' : ''}${q.chg.toFixed(2)} ` : ''}
                      {chgPct != null ? pct(chgPct) : ''}
                    </div>
                  </div>
                  <div className="shrink-0 flex flex-col gap-1">
                    <button onClick={() => setModal({ item: it, side: 'buy' })}
                            className="px-2.5 py-1 rounded text-[11px] bg-up text-white">买</button>
                    <button onClick={() => setModal({ item: it, side: 'sell' })}
                            className="px-2.5 py-1 rounded text-[11px] bg-down text-black">卖</button>
                  </div>
                  <button onClick={() => removeWatch(it.code)} title="移出自选"
                          className="shrink-0 text-muted hover:text-up px-1 text-sm">×</button>
                </div>
              )
            })}
          </div>
        )}
      </div>

      {modal && (
        <div className="fixed inset-0 bg-black/60 flex items-center justify-center z-50 p-4"
             onClick={() => setModal(null)}>
          <div className="card w-full max-w-xs max-h-[90vh] overflow-y-auto text-xs"
               onClick={e => e.stopPropagation()}>
            <div className="flex items-center justify-between px-2 pt-2">
              <div className="font-medium text-sm truncate">
                {modal.side === 'buy' ? '买入' : '卖出'} · {modal.item.name || modal.item.code}
                <span className="num text-muted text-[11px] ml-1.5">{modal.item.code}</span>
              </div>
              <button className="text-muted hover:text-slate-200 px-1" onClick={() => setModal(null)}>✕</button>
            </div>
            <OrderPanel
              saveId={saveId} code={modal.item.code} name={modal.item.name}
              holding={modalHolding} account={detail?.account}
              lastPx={modalLast} preopen={detail?.preopen}
              priceKey={modal.item.code} defaultSide={modal.side}
              onPlaced={async () => { await refresh(); await load() }} />
          </div>
        </div>
      )}
    </Shell>
  )
}
