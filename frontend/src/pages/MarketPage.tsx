import { useCallback, useEffect, useState } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { api, type IndexQuote, type MarketStats } from '../lib/api'
import { Shell, cls, pct, useSaveDetail } from '../components/Shell'

type RankTab = 'gainers' | 'losers' | 'limit_up' | 'limit_down' | 'amount'

export default function MarketPage() {
  const { id } = useParams()
  const saveId = Number(id)
  const nav = useNavigate()
  const { detail, err, setErr, refresh } = useSaveDetail(saveId)
  const [indices, setIndices] = useState<IndexQuote[]>([])
  const [stats, setStats] = useState<MarketStats | null>(null)
  const [tab, setTab] = useState<RankTab>('gainers')
  const [advancing, setAdvancing] = useState(false)

  const load = useCallback(async () => {
    try {
      const [i, s] = await Promise.all([api.indices(saveId), api.stats(saveId)])
      setIndices(i.indices)
      setStats(s)
    } catch (e: any) { setErr(e.message) }
  }, [saveId, setErr])

  useEffect(() => { load() }, [load])

  async function doAdvance() {
    setAdvancing(true)
    try { await api.advance(saveId); await refresh(); await load() }
    catch (e: any) { setErr(e.message) } finally { setAdvancing(false) }
  }

  const go = (code: string) => nav(`/trade/${saveId}?code=${code}&period=day`)

  const major = indices.filter(i => i.kind === 'index')
  const sectors = indices.filter(i => i.kind !== 'index')

  const list = !stats ? [] : {
    gainers: stats.gainers, losers: stats.losers,
    limit_up: stats.limit_up_list, limit_down: stats.limit_down_list,
    amount: stats.amount_top,
  }[tab]

  const tabs: [RankTab, string][] = [
    ['gainers', '涨幅榜'], ['losers', '跌幅榜'],
    ['limit_up', `涨停 ${stats?.limit_up ?? 0}`],
    ['limit_down', `跌停 ${stats?.limit_down ?? 0}`],
    ['amount', '成交额'],
  ]

  return (
    <Shell saveId={saveId} detail={detail} tab="market" onAdvance={doAdvance} advancing={advancing}>
      <div className="h-full overflow-auto p-2 space-y-2 text-xs">
        {err && <div className="text-up">{err}</div>}

        {/* 涨跌概览 */}
        {stats && (
          <div className="card p-2 flex flex-wrap items-center gap-x-4 gap-y-1">
            <span className="text-muted">{stats.date}{stats.preopen ? '（盘前）' : ''}</span>
            <span>涨 <b className="text-up num">{stats.up}</b></span>
            <span>跌 <b className="text-down num">{stats.down}</b></span>
            <span>平 <b className="num">{stats.flat}</b></span>
            <span>涨停 <b className="text-up num">{stats.limit_up}</b></span>
            <span>跌停 <b className="text-down num">{stats.limit_down}</b></span>
            <span className="text-muted">共 {stats.total} 只</span>
            <span className="flex-1" />
            <div className="flex h-2 w-40 rounded overflow-hidden bg-line">
              <div className="bg-up" style={{ width: `${(stats.up / Math.max(1, stats.total)) * 100}%` }} />
              <div className="bg-slate-500" style={{ width: `${(stats.flat / Math.max(1, stats.total)) * 100}%` }} />
              <div className="bg-down" style={{ width: `${(stats.down / Math.max(1, stats.total)) * 100}%` }} />
            </div>
          </div>
        )}

        {/* 大盘指数 */}
        <div>
          <div className="text-muted mb-1 px-1">大盘指数</div>
          <div className="grid grid-cols-2 md:grid-cols-4 xl:grid-cols-6 gap-1">
            {major.map(i => (
              <button key={i.code} onClick={() => go(i.code)}
                      className="card p-2 text-left hover:border-accent/60">
                <div className="truncate text-slate-300">{i.name}</div>
                <div className={`num text-base ${cls(i.pct)}`}>{i.close.toFixed(2)}</div>
                <div className={`num text-[11px] ${cls(i.pct)}`}>{pct(i.pct)}</div>
              </button>
            ))}
          </div>
        </div>

        {/* 板块 */}
        {sectors.length > 0 && (
          <div>
            <div className="text-muted mb-1 px-1">板块（上证行业指数 · 真实日线）</div>
            <div className="grid grid-cols-2 md:grid-cols-5 gap-1">
              {sectors.map(i => (
                <button key={i.code} onClick={() => go(i.code)}
                        className="card px-2 py-1.5 flex items-center gap-2 hover:border-accent/60">
                  <span className="truncate flex-1 text-left">{i.name}</span>
                  <span className={`num ${cls(i.pct)}`}>{pct(i.pct)}</span>
                </button>
              ))}
            </div>
          </div>
        )}

        {/* 榜单 */}
        <div>
          <div className="flex items-center gap-1 mb-1">
            {tabs.map(([k, label]) => (
              <button key={k} onClick={() => setTab(k)}
                      className={`px-2 py-1 rounded ${tab === k ? 'bg-line text-white' : 'text-muted'}`}>
                {label}
              </button>
            ))}
          </div>
          <div className="card overflow-hidden">
            <table className="w-full min-w-[560px]">
              <thead className="text-muted bg-panel/60">
                <tr>
                  <th className="text-left px-2 py-1 font-normal">代码</th>
                  <th className="text-left font-normal">名称</th>
                  <th className="text-right font-normal">现价</th>
                  <th className="text-right font-normal">涨跌幅</th>
                  <th className="text-right px-2 font-normal">成交额</th>
                </tr>
              </thead>
              <tbody>
                {list.map(r => (
                  <tr key={r.code} className="border-t border-line/40 cursor-pointer hover:bg-line/40"
                      onClick={() => go(r.code)}>
                    <td className="px-2 py-1 num text-muted">{r.code}</td>
                    <td>{r.name}</td>
                    <td className="text-right num">{r.last.toFixed(2)}</td>
                    <td className={`text-right num ${cls(r.pct)}`}>
                      {pct(r.pct)}
                      {r.limit_up && <span className="ml-1 text-[10px] text-up">涨停</span>}
                      {r.limit_down && <span className="ml-1 text-[10px] text-down">跌停</span>}
                    </td>
                    <td className="text-right px-2 num text-muted">
                      {r.amount > 1e8 ? (r.amount / 1e8).toFixed(2) + '亿' : (r.amount / 1e4).toFixed(0) + '万'}
                    </td>
                  </tr>
                ))}
                {!list.length && (
                  <tr><td colSpan={5} className="px-2 py-4 text-muted">暂无数据</td></tr>
                )}
              </tbody>
            </table>
          </div>
        </div>
      </div>
    </Shell>
  )
}
