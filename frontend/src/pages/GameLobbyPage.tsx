import { useEffect, useState } from 'react'
import { Avatar } from '../components/Avatar'
import { useNavigate, useParams } from 'react-router-dom'
import { api, type GameDetail } from '../lib/api'

export default function GameLobbyPage() {
  const { id } = useParams()
  const gid = Number(id)
  const nav = useNavigate()
  const [g, setG] = useState<GameDetail | null>(null)
  const [err, setErr] = useState('')
  const [busy, setBusy] = useState(false)

  async function load() {
    try { setG(await api.gameDetail(gid)) } catch (e: any) { setErr(e.message) }
  }
  useEffect(() => {
    load()
    const t = setInterval(load, 3000)
    return () => clearInterval(t)
  }, [gid])

  useEffect(() => {
    if (g?.status === 'running') nav(`/games/${gid}/play`, { replace: true })
    if (g?.status === 'settled') nav(`/games/${gid}/result`, { replace: true })
  }, [g?.status])

  async function start() {
    setBusy(true); setErr('')
    try { await api.startGame(gid); nav(`/games/${gid}/play`) }
    catch (e: any) { setErr(e.message) } finally { setBusy(false) }
  }

  async function leave() {
    nav('/games')
  }

  if (!g) {
    return <div className="max-w-2xl mx-auto p-4 text-xs text-muted">{err || '加载中…'}</div>
  }
  const BOARD_LABEL: Record<string, string> = { main: '主板', gem: '创业板', star: '科创板', bj: '北交所' }
  const masked = !!g.masked
  const nameShow = masked ? `神秘股（${BOARD_LABEL[g.board || ''] || 'A股'}）` : `${g.name} ${g.code}`

  return (
    <div className="max-w-2xl mx-auto p-3 sm:p-4 space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <div className="text-xl font-bold whitespace-nowrap">{g.title}</div>
          <div className="text-xs text-muted">{nameShow} · {g.start_date} ~ {g.end_date}</div>
        </div>
        <button className="btn-ghost" onClick={leave}>返回列表</button>
      </div>

      {err && <div className="text-up text-xs">{err}</div>}

      <div className="card p-4 text-center space-y-1">
        <div className="text-xs text-muted">邀请码</div>
        <div className="text-3xl font-bold tracking-[0.3em] num">{g.invite_code}</div>
        <div className="text-[11px] text-muted">把码发给朋友，或在联机列表里直接进来</div>
      </div>

      <div className="card p-3 space-y-2">
        <div className="text-xs text-muted">玩家（{g.member_count}/5）</div>
        <div className="space-y-1 text-sm">
          {g.members.map(m => (
            <div key={m.user_id} className="flex items-center gap-2">
              <Avatar avatar={m.avatar} name={m.username} size={20} />
              <span className="truncate">{m.nickname || m.username}</span>
              {m.user_id === g.host_user_id && <span className="text-[10px] text-accent">房主</span>}
            </div>
          ))}
        </div>
      </div>

      <div className="card p-3 text-[11px] text-muted space-y-1">
        <div>· 同一只股票、同一区间，各自推进时间，互不阻塞</div>
        <div>· 永远看不到超过你自己进度的行情/对手操作</div>
        <div>· 限时到点强制平仓，按总资产排名</div>
        <div>· 区间 {g.start_date} ~ {g.end_date}，限时 {Math.round(g.time_limit_sec / 60)} 分钟，初始资金 {Math.round(g.initial_cash ?? 100000)}</div>
        {masked && <div>· 随机抽股：买卖时看不到代码和名字，结算后揭晓</div>}
      </div>

      {g.is_host ? (
        <button className="btn-primary w-full py-2.5" disabled={busy || g.member_count < 2} onClick={start}>
          {g.member_count < 2 ? '等至少 2 人才能开始' : busy ? '开始中…' : `开始（${g.member_count} 人）`}
        </button>
      ) : (
        <div className="text-center text-xs text-muted py-2">等房主开始…</div>
      )}
    </div>
  )
}
