import { useEffect, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { api, type GameRow } from '../lib/api'
import LanPanel from '../components/LanPanel'

const DAYS_OPTS = [30, 100, 250]  // 30 天 / 约半年 / 约一年
const MIN_OPTS = [5, 10, 15, 30]

const BOARD_LABEL: Record<string, string> = { main: '主板', gem: '创业板', star: '科创板', bj: '北交所' }
const boardLabel = (b?: string) => BOARD_LABEL[b || ''] || 'A股'
/** 随机抽股的房间结算前打码：只显示板块，不显示代码/名字 */
const isMasked = (g: { masked?: boolean; status: string }) => !!g.masked && g.status !== 'settled'

export default function GamesPage() {
  const nav = useNavigate()
  const [games, setGames] = useState<GameRow[]>([])
  const [loading, setLoading] = useState(true)
  const [err, setErr] = useState('')
  const [showCreate, setShowCreate] = useState(false)
  const [code, setCode] = useState('')
  // 开局日留空 = 随机在数据覆盖范围里抽一段连续区间
  const [startDate, setStartDate] = useState('')
  const [days, setDays] = useState('30')
  const [minutes, setMinutes] = useState(10)
  const [cash, setCash] = useState('100000')
  const [joinCode, setJoinCode] = useState('')

  // 自己的 user_id：用来判断「这房是不是我开的」（房主才能解散）
  const [me, setMe] = useState(0)

  async function load() {
    setLoading(true)
    try { setGames((await api.games()).games) } catch (e: any) { setErr(e.message) }
    setLoading(false)
  }
  useEffect(() => {
    load()
    api.me().then(p => setMe(p.id)).catch(() => {})
    const t = setInterval(load, 4000)
    return () => clearInterval(t)
  }, [])

  const [creating, setCreating] = useState(false)
  async function create() {
    // 防重复提交：建房请求可能几秒，期间按钮 disabled，连点也进不来
    if (creating) return
    setCreating(true)
    setErr('')
    try {
      const cashNum = Number(cash)
      if (!(cashNum >= 5000)) { setErr('初始资金至少 5000'); setCreating(false); return }
      const daysNum = Number(days)
      if (!(daysNum >= 30)) { setErr('区间至少 30 个交易日'); setCreating(false); return }
      const g = await api.createGame({
        title: '对战', code: code.trim() || null, start_date: startDate,
        days: daysNum, time_limit_sec: minutes * 60, initial_cash: cashNum,
      })
      nav(`/games/${g.id}/lobby`)
    } catch (e: any) { setErr(e.message); setCreating(false) }
  }

  // 加入要几秒（房主要替他建存档），没有反馈就会被当成没反应狂点
  const [busyId, setBusyId] = useState<number | null>(null)

  async function join(id: number) {
    if (busyId !== null) return
    setBusyId(id)
    setErr('')
    try {
      await api.joinGame(id)
      nav(`/games/${id}/lobby`)
    } catch (e: any) {
      setErr(e.message)
    } finally {
      setBusyId(null)
    }
  }

  async function drop(id: number) {
    if (!confirm('解散这个房间？房间里的存档会一起删掉')) return
    setErr('')
    try {
      await api.deleteGame(id)
      await load()
    } catch (e: any) { setErr(e.message) }
  }

  async function joinByCode() {
    setErr('')
    try {
      const g = await api.joinGameByCode(joinCode.trim().toUpperCase())
      nav(`/games/${g.id}/lobby`)
    } catch (e: any) { setErr(e.message) }
  }

  const statusText = (s: string) => (s === 'waiting' ? '等人中' : s === 'running' ? '进行中' : '已结束')
  const statusCls = (s: string) => (s === 'waiting' ? 'text-accent' : s === 'running' ? 'text-up' : 'text-muted')

  return (
    <div className="max-w-3xl mx-auto p-3 sm:p-4 space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0">
          <div className="text-xl font-bold whitespace-nowrap">联机对战</div>
          <div className="text-xs text-muted">同一只股票、同一区间、同一份行情，各自推进，比谁赚得多</div>
        </div>
        <div className="flex gap-2 shrink-0">
          <button className="btn-primary" onClick={() => setShowCreate(true)}>+ 开房</button>
          <button className="btn-ghost" onClick={() => nav('/')}>我的存档</button>
        </div>
      </div>

      {err && <div className="text-up text-xs">{err}</div>}

      <LanPanel onChanged={load} />

      {/* 邀请码加入 */}
      <div className="card p-3 flex items-center gap-2">
        <span className="text-xs text-muted shrink-0">邀请码</span>
        <input className="input !py-1 !text-xs flex-1 uppercase" placeholder="6 位邀请码"
               value={joinCode} onChange={e => setJoinCode(e.target.value)} />
        <button className="btn-ghost shrink-0" onClick={joinByCode} disabled={!joinCode.trim()}>加入</button>
      </div>

      {showCreate && (
        <div className="card p-3 space-y-2 text-xs">
          <div className="font-medium text-sm">开一个新房间</div>
          <label className="block">
            <span className="label">指定股票代码（留空随机抽卡）</span>
            <input className="input !py-1 !text-xs num" placeholder="如 600036，留空随机"
                   value={code} onChange={e => setCode(e.target.value)} />
          </label>
          <label className="block">
            <span className="label">初始资金（至少 5000）</span>
            <input className="input !py-1 !text-xs num" inputMode="numeric"
                   value={cash} onChange={e => setCash(e.target.value)} />
          </label>
          <label className="block">
            <span className="label">开局日（留空 = 随机抽一段连续区间）</span>
            <input type="date" className="input !py-1 !text-xs" min="2025-04-24" max="2026-11-01"
                   value={startDate} onChange={e => setStartDate(e.target.value)} />
          </label>
          <div>
            <span className="label">区间长度（交易日）</span>
            <div className="grid grid-cols-3 gap-1 mb-1.5">
              {DAYS_OPTS.map(d => (
                <button key={d} onClick={() => setDays(String(d))}
                        className={`py-1.5 rounded text-xs ${Number(days) === d ? 'bg-accent text-white' : 'bg-line/50 text-muted'}`}>
                  {d === 30 ? '30 天' : d === 100 ? '约半年' : '约一年'}
                </button>
              ))}
            </div>
            <input className="input !py-1 !text-xs num" inputMode="numeric" placeholder="自定义交易日数"
                   value={days} onChange={e => setDays(e.target.value)} />
          </div>
          <div>
            <span className="label">现实限时</span>
            <div className="grid grid-cols-4 gap-1">
              {MIN_OPTS.map(m => (
                <button key={m} onClick={() => setMinutes(m)}
                        className={`py-1.5 rounded text-xs ${minutes === m ? 'bg-accent text-white' : 'bg-line/50 text-muted'}`}>
                  {m} 分钟
                </button>
              ))}
            </div>
          </div>
          <div className="flex gap-2 pt-1">
            <button className="btn-primary flex-1 disabled:opacity-60" onClick={create} disabled={creating}>
              {creating ? '创建中…' : '创建'}
            </button>
            <button className="btn-ghost" onClick={() => setShowCreate(false)} disabled={creating}>取消</button>
          </div>
        </div>
      )}

      {loading && !games.length && <div className="text-xs text-muted">加载中…</div>}
      {!loading && !games.length && (
        <div className="card p-6 text-center text-xs text-muted">现在没有开着的房间，点「+ 开房」叫朋友来</div>
      )}

      <div className="space-y-2">
        {games.map(g => (
          <div key={g.id} className="card p-3 flex items-center gap-2">
            {g.status === 'waiting' && g.host_user_id === me && (
              <button className="shrink-0 text-[11px] text-muted hover:text-down"
                      onClick={() => drop(g.id)}>解散</button>
            )}
            <div className="min-w-0 flex-1">
              <div className="flex items-baseline gap-2 flex-wrap">
                <span className="font-medium">{isMasked(g) ? `神秘股（${boardLabel((g as any).board)}）` : (g.name || g.code)}</span>
                {!isMasked(g) && <span className="num text-[11px] text-muted">{g.code}</span>}
                <span className={`text-[11px] ${statusCls(g.status)}`}>{statusText(g.status)}</span>
              </div>
              <div className="text-[11px] text-muted num mt-0.5">
                {g.start_date} ~ {g.end_date} · {g.members} 人 · 限时 {Math.round(g.time_limit_sec / 60)} 分
                {g.initial_cash ? ` · 资金 ${Math.round(g.initial_cash)}` : ''}
              </div>
            </div>
            {g.joined ? (
              <button className="btn-primary shrink-0 !px-3 !py-1.5"
                      onClick={() => nav(g.status === 'settled' ? `/games/${g.id}/result`
                        : g.status === 'running' ? `/games/${g.id}/play` : `/games/${g.id}/lobby`)}>
                {g.status === 'settled' ? '看结果' : g.status === 'running' ? '进入' : '等待室'}
              </button>
            ) : g.status === 'waiting' ? (
              <button className="btn-ghost shrink-0 !px-3 !py-1.5 disabled:opacity-60"
                      disabled={busyId !== null} onClick={() => join(g.id)}>
                {busyId === g.id ? '加入中…' : '加入'}
              </button>
            ) : (
              <span className="shrink-0 text-[11px] text-muted px-2">已开局</span>
            )}
          </div>
        ))}
      </div>
    </div>
  )
}
