import { useEffect, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { api, dumpLog, setToken, type SaveRow } from '../lib/api'
import { toast } from '../components/Toaster'
import { Brand, Logo } from '../components/Logo'

function fmtPct(v: number) {
  return (v >= 0 ? '+' : '') + v.toFixed(2) + '%'
}
const money = (v: number) => v.toLocaleString('zh-CN', { minimumFractionDigits: 2, maximumFractionDigits: 2 })

const DAYS_OPTS = [30, 100, 250]  // 30 天 / 约半年 / 约一年

/** 粗略进度：已走日期 / 总日期，只用于卡片上的进度条 */
function progressOf(s: SaveRow) {
  if (s.status === 'settled') return 100
  if (!s.end_date) return 8
  const a = Date.parse(s.start_ts.slice(0, 10)).valueOf()
  const b = Date.parse(s.current_ts.slice(0, 10)).valueOf()
  const e = Date.parse(s.end_date).valueOf()
  if (!(e > a)) return 8
  return Math.max(4, Math.min(100, Math.round(((b - a) / (e - a)) * 100)))
}

export default function SavesPage() {
  const nav = useNavigate()
  const [saves, setSaves] = useState<SaveRow[]>([])
  const [loading, setLoading] = useState(true)
  const [showCreate, setShowCreate] = useState(false)
  const [name, setName] = useState('')
  // 开局日留空 = 在数据覆盖范围里随机抽一段连续区间（同联机开房）
  const [startDate, setStartDate] = useState('')
  const [days, setDays] = useState('30')
  const [cash, setCash] = useState('100000')
  const [creating, setCreating] = useState(false)
  const [err, setErr] = useState('')

  const [noData, setNoData] = useState(false)
  const [indexBuilding, setIndexBuilding] = useState(false)

  async function load() {
    setLoading(true)
    try {
      // 存档列表和行情状态并行取：dataStatus 冷启动要扫大库，不能挡住存档渲染
      await api.saves().then(r => { setSaves(r.saves); setLoading(false) })
      api.dataStatus().catch(() => null).then(st => {
        if (st && !st.ready) setNoData(true)
        setIndexBuilding(!!st?.index_building)
      })
    } catch (e: any) { setErr(e.message); setLoading(false) }
    setLoading(false)
  }
  useEffect(() => { load() }, [])

  async function create() {
    if (creating) return
    setCreating(true)
    setErr('')
    try {
      const cashNum = Number(cash)
      if (!(cashNum >= 5000)) { setErr('初始资金至少 5000'); setCreating(false); return }
      const daysNum = Number(days)
      if (!(daysNum >= 30)) { setErr('区间至少 30 个交易日'); setCreating(false); return }
      const r = await api.createSave({
        name: name || '新存档', start_date: startDate,
        days: daysNum, initial_cash: cashNum,
      })
      setShowCreate(false); setName('')
      nav(`/trade/${r.save_id}`)
    } catch (e: any) { setErr(e.message); setCreating(false) }
  }

  async function del(id: number, nm: string) {
    if (!confirm(`删除存档「${nm}」？交易记录全部清掉，不可恢复。`)) return
    try { await api.deleteSave(id); load() } catch (e: any) { setErr(e.message) }
  }

  const active = saves.filter(s => s.status !== 'settled')
  const best = saves.length ? Math.max(...saves.map(s => s.pnl_pct)) : 0
  const worst = saves.length ? Math.min(...saves.map(s => s.pnl_pct)) : 0
  const last = saves[0]

  return (
    <div className="h-full overflow-auto bg-bg text-slate-200 relative">
      <div className="pointer-events-none absolute inset-x-0 top-0 h-80 bg-[radial-gradient(600px_280px_at_20%_0%,rgba(90,155,255,0.16),transparent_70%)]" />
      <div className="relative max-w-5xl mx-auto px-3 sm:px-6 py-4 sm:py-6">
        {/* 顶栏 */}
        <header className="flex items-center gap-2">
          <div className="min-w-0">
            <Brand size={34} />
          </div>
          <span className="flex-1" />
          <button className="pill-btn" onClick={() => nav('/games')}>联机对战</button>
          <button className="pill-btn hidden xs:inline-flex" onClick={() => nav('/data')}>数据</button>
          <button
            className="w-8 h-8 rounded-full bg-accent text-white text-xs font-bold grid place-items-center shrink-0"
            title="我的" onClick={() => nav('/account')}>
            我
          </button>
        </header>

        {/* Hero */}
        <section className="mt-8 sm:mt-10">
          <div className="text-[11px] font-semibold tracking-[0.18em] text-accent">HISTORY, LIVE AGAIN</div>
          <h1 className="text-2xl sm:text-3xl font-bold mt-2 tracking-tight">我的存档</h1>
          <p className="text-xs sm:text-[13px] text-muted leading-relaxed mt-1.5 max-w-lg">
            回到任意一天，用真实的 5 分钟 K 线一根一根往前推。自己下单、自己亏、自己复盘。
          </p>
          <div className="flex flex-wrap gap-2 mt-4">
            <button
              className="px-4 py-2.5 rounded-xl text-[13px] font-semibold text-white bg-gradient-to-br from-[#5a9bff] to-[#3a6ff0] shadow-[0_8px_28px_-10px_rgba(74,125,255,0.7)] active:scale-[0.98] transition"
              onClick={() => { setErr(''); setShowCreate(true) }}>
              ＋ 新开一局
            </button>
            {last && (
              <button className="btn-ghost !px-4 !py-2.5 !text-[13px]" onClick={() => nav(`/trade/${last.id}`)}>
                继续上次：{last.name} →
              </button>
            )}
          </div>
        </section>

        {/* 统计 */}
        <section className="grid grid-cols-2 sm:grid-cols-4 gap-2 sm:gap-3 mt-6">
          {[
            ['存档', String(saves.length), ''],
            ['进行中', String(active.length), ''],
            ['最佳收益', fmtPct(best), best >= 0 ? 'text-up' : 'text-down'],
            ['最差收益', fmtPct(worst), worst >= 0 ? 'text-up' : 'text-down'],
          ].map(([k, v, c]) => (
            <div key={k} className="rounded-2xl border border-line bg-gradient-to-b from-panel2 to-panel px-3 sm:px-4 py-3">
              <div className="text-[11px] text-muted tracking-wide">{k}</div>
              <div className={`text-lg sm:text-xl font-bold num mt-0.5 ${c}`}>{v}</div>
            </div>
          ))}
        </section>

        {err && <div className="text-sm text-up mt-3">{err}</div>}

        {indexBuilding && (
          <div className="mt-3 rounded-2xl border border-accent/60 bg-panel p-4 space-y-1.5">
            <div className="text-sm font-medium text-accent">正在为行情建索引（只做一次）</div>
            <div className="text-xs text-muted">
              首次启动或刚导入数据包后需要几十秒；这期间推进会很慢，建完就恢复正常。
            </div>
          </div>
        )}

        {noData && (
          <div className="mt-3 rounded-2xl border border-[#f0b429]/60 bg-panel p-4 space-y-1.5">
            <div className="text-sm font-medium text-[#f0b429]">还没有行情数据</div>
            <div className="text-xs text-muted">
              先去「数据准备」下载一批 5 分钟历史行情，下载完再回来建存档。
            </div>
            <button className="btn-primary mt-1" onClick={() => nav('/data')}>去下载数据</button>
          </div>
        )}

        {/* 存档列表 */}
        <section className="mt-8">
          <div className="flex items-baseline gap-2 mb-3">
            <h2 className="text-sm font-semibold">存档列表</h2>
            <span className="text-[11px] text-muted">按最近更新排序</span>
          </div>

          {loading ? (
            <div className="text-muted text-sm">加载中…</div>
          ) : saves.length === 0 ? (
            <div className="rounded-2xl border border-dashed border-line p-10 text-center text-muted text-sm">
              还没有存档，点「＋ 新开一局」开一局
            </div>
          ) : (
            <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-3">
              {saves.map(s => {
                const done = s.status === 'settled'
                const up = s.pnl_pct >= 0
                return (
                  <div
                    key={s.id}
                    onClick={() => nav(`/trade/${s.id}`)}
                    className={`group relative overflow-hidden rounded-2xl border bg-gradient-to-b from-panel2 to-panel p-4 cursor-pointer transition duration-150 hover:-translate-y-0.5 hover:border-[#3a5a94] hover:shadow-[0_16px_36px_-18px_rgba(60,110,220,0.6)] ${done ? 'border-line' : 'border-[#243250]'}`}
                  >
                    {!done && <div className="absolute inset-x-0 top-0 h-px bg-gradient-to-r from-transparent via-accent/60 to-transparent" />}
                    <div className="flex items-center gap-2">
                      <div className="font-semibold text-sm truncate flex-1">{s.name}</div>
                      <span className={`shrink-0 text-[10px] px-2 py-0.5 rounded-full border ${done
                        ? 'bg-slate-500/10 text-slate-400 border-slate-600/40'
                        : 'bg-down/10 text-down border-down/25'}`}>
                        {done ? '已结算' : '进行中'}
                      </span>
                    </div>
                    <div className="text-[11px] text-muted num mt-1.5 truncate">
                      {s.date}{s.end_date ? ` → ${s.end_date}` : ''}
                    </div>
                    <div className="text-xl font-bold num mt-3">{money(s.nav)}</div>
                    <div className={`text-xs font-semibold num mt-0.5 ${up ? 'text-up' : 'text-down'}`}>{fmtPct(s.pnl_pct)}</div>
                    <div className="h-[3px] rounded bg-[#1a2333] mt-3 overflow-hidden">
                      <div
                        className="h-full rounded bg-gradient-to-r from-[#3a6ff0] to-[#5a9bff]"
                        style={{ width: `${progressOf(s)}%` }}
                      />
                    </div>
                    <div className="flex items-center justify-between mt-3 text-[10px] text-muted">
                      <span className="num">起始 {s.start_ts.slice(0, 10)}</span>
                      <button
                        className="border-0 bg-transparent text-[11px] text-[#5b677b] hover:text-up transition-colors"
                        onClick={e => { e.stopPropagation(); del(s.id, s.name) }}>
                        删除
                      </button>
                    </div>
                  </div>
                )
              })}
            </div>
          )}
        </section>

        {/* 底部工具 */}
        <footer className="mt-7 pt-4 border-t border-line flex flex-wrap gap-1 text-[11px] text-muted">
          <button className="tool-link" onClick={() => nav('/data')}>数据准备</button>
          <button className="tool-link" onClick={() => nav('/account')}>我的</button>
          <button className="tool-link" onClick={async () => {
            try { toast('日志已导出', await dumpLog()) } catch (e: any) { toast('导出失败', e.message, 'err') }
          }}>导出日志</button>
          <button className="tool-link" onClick={() => { setToken(null); api.logout().catch(() => {}); nav('/login') }}>退出登录</button>
        </footer>
      </div>

      {/* 新建存档弹窗 */}
      {showCreate && (
        <div
          className="fixed inset-0 z-40 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4"
          onClick={() => { if (!creating) setShowCreate(false) }}>
          <div className="w-full max-w-md rounded-2xl border border-[#24314a] bg-[#0f1622] p-5 shadow-[0_30px_80px_-20px_#000]"
               onClick={e => e.stopPropagation()}>
            <div className="flex items-center gap-2">
              <Logo size={28} />
              <div>
                <h3 className="text-base font-semibold">新开一局</h3>
                <p className="text-[11px] text-muted mt-0.5">开局日留空就随机抽一段连续区间</p>
              </div>
            </div>

            <div className="space-y-3 mt-4">
              <div>
                <div className="label">存档名</div>
                <input className="input" value={name} onChange={e => setName(e.target.value)} placeholder="比如：2025 夏天" />
              </div>
              <div>
                <div className="label">初始资金（至少 5000）</div>
                <input className="input num" inputMode="numeric" value={cash} onChange={e => setCash(e.target.value)} />
              </div>
              <div>
                <div className="label">开局日（留空 = 随机）</div>
                <input className="input" type="date" min="2025-04-24" max="2026-11-01"
                       value={startDate} onChange={e => setStartDate(e.target.value)} />
              </div>
              <div>
                <div className="label">区间长度（交易日）</div>
                <div className="grid grid-cols-3 gap-1.5 mb-1.5">
                  {DAYS_OPTS.map(d => (
                    <button key={d} type="button" onClick={() => setDays(String(d))}
                            className={`py-2 rounded-xl border text-xs transition ${Number(days) === d
                              ? 'bg-accent/15 border-accent text-white'
                              : 'bg-bg border-line text-muted hover:border-[#2c3d5e]'}`}>
                      {d === 30 ? '30 天' : d === 100 ? '约半年' : '约一年'}
                    </button>
                  ))}
                </div>
                <input className="input !py-1.5 !text-xs num" inputMode="numeric" placeholder="自定义交易日数"
                       value={days} onChange={e => setDays(e.target.value)} />
              </div>
            </div>

            {err && <div className="text-up text-xs mt-3">{err}</div>}

            <div className="flex gap-2 justify-end mt-5">
              <button className="btn-ghost" onClick={() => setShowCreate(false)} disabled={creating}>取消</button>
              <button className="btn-primary disabled:opacity-60" onClick={create} disabled={creating}>
                {creating ? '创建中…' : '创建并开局'}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  )
}
