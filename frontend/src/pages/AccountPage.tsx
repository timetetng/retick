import { useEffect, useRef, useState } from 'react'
import { api, type MatchRecord, type Profile } from '../lib/api'
import { toast } from '../components/Toaster'
import { Avatar } from '../components/Avatar'

function fmtDate(s: string) {
  return s ? s.slice(5, 16).replace('T', ' ') : ''
}

export default function AccountPage() {
  const [p, setP] = useState<Profile | null>(null)
  const [matches, setMatches] = useState<MatchRecord[]>([])
  const [nick, setNick] = useState('')
  const [saving, setSaving] = useState(false)
  const [err, setErr] = useState('')
  const fileRef = useRef<HTMLInputElement>(null)

  async function load() {
    try {
      const me = await api.me()
      setP(me)
      setNick(me.nickname || '')
      const m = await api.myMatches(30)
      setMatches(m.matches || [])
    } catch (e: any) { setErr(e.message) }
  }
  useEffect(() => { load() }, [])

  async function saveNick() {
    setSaving(true); setErr('')
    try {
      setP(await api.updateMe({ nickname: nick.trim() }))
      toast('昵称已更新')
    } catch (e: any) { setErr(e.message) } finally { setSaving(false) }
  }

  /** 选本地图片压成 256px 的 data URL，避免把大图塞进库里 */
  function pickAvatar(e: React.ChangeEvent<HTMLInputElement>) {
    const f = e.target.files?.[0]
    if (!f) return
    const reader = new FileReader()
    reader.onload = () => {
      const img = new Image()
      img.onload = async () => {
        const size = 256
        const c = document.createElement('canvas')
        c.width = size; c.height = size
        const g = c.getContext('2d')!
        const s = Math.min(img.width, img.height)
        g.drawImage(img, (img.width - s) / 2, (img.height - s) / 2, s, s, 0, 0, size, size)
        const url = c.toDataURL('image/jpeg', 0.82)
        try {
          setP(await api.updateMe({ avatar: url }))
          toast('头像已更新')
        } catch (err: any) { setErr(err.message) }
      }
      img.src = String(reader.result)
    }
    reader.readAsDataURL(f)
  }

  const winRate = p && p.matches > 0 ? (p.wins / p.matches) * 100 : 0

  return (
    <div className="h-full overflow-auto bg-bg text-slate-200">
      <div className="max-w-2xl mx-auto p-3 space-y-3">
        <div className="flex items-center gap-2">
          <button className="btn-ghost !px-2 !py-1 text-xs" onClick={() => history.back()}>返回</button>
          <h1 className="text-sm font-medium">账号</h1>
        </div>

        {err && <div className="text-up text-xs">{err}</div>}

        {p && (
          <div className="card p-3 flex items-center gap-3">
            <button className="relative shrink-0" onClick={() => fileRef.current?.click()}>
              {p.avatar
                ? <img src={p.avatar} alt="头像" className="w-16 h-16 rounded-full object-cover border border-line" />
                : <div className="w-16 h-16 rounded-full bg-line/60 grid place-items-center text-muted text-xs">无头像</div>}
              <span className="absolute -bottom-1 -right-1 text-[10px] bg-panel border border-line rounded px-1">换</span>
            </button>
            <input ref={fileRef} type="file" accept="image/*" className="hidden" onChange={pickAvatar} />

            <div className="flex-1 min-w-0">
              <div className="text-xs text-muted">用户名</div>
              <div className="text-sm num truncate">{p.username}</div>
              <div className="flex items-center gap-1.5 mt-1.5">
                <input className="input !py-1 !text-xs flex-1" placeholder="昵称（最多 12 字）" maxLength={12}
                       value={nick} onChange={e => setNick(e.target.value)} />
                <button className="btn-primary !px-3 !py-1 text-xs shrink-0" disabled={saving} onClick={saveNick}>
                  保存
                </button>
              </div>
            </div>
          </div>
        )}

        {p && (
          <div className="grid grid-cols-2 sm:grid-cols-4 gap-2">
            {[
              ['总场次', String(p.matches)],
              ['胜场', String(p.wins)],
              ['胜率', `${winRate.toFixed(0)}%`],
              ['平均收益', `${p.avg_pnl_pct >= 0 ? '+' : ''}${p.avg_pnl_pct.toFixed(2)}%`],
            ].map(([k, v]) => (
              <div key={k} className="card p-2">
                <div className="text-[11px] text-muted">{k}</div>
                <div className="text-base num">{v}</div>
              </div>
            ))}
          </div>
        )}

        <div className="card p-0 overflow-hidden">
          <div className="px-3 py-2 text-xs text-muted border-b border-line">最近战绩</div>
          {!matches.length && <div className="p-3 text-xs text-muted">还没打过联机对战</div>}
          {matches.map(m => (
            <div key={`${m.game_id}-${m.played_at}`} className="flex items-center gap-2 px-3 py-1.5 border-b border-line/50 last:border-0 text-xs">
              <Avatar avatar={p?.avatar} name={p?.nickname || p?.username} size={18} />
              <span className={`num w-8 shrink-0 ${m.rank === 1 ? 'text-accent' : 'text-muted'}`}>#{m.rank}</span>
              <span className="flex-1 truncate">{m.title}<span className="text-muted ml-1 num">{m.code}</span></span>
              <span className={`num w-16 text-right ${m.pnl_pct >= 0 ? 'text-up' : 'text-down'}`}>
                {m.pnl_pct >= 0 ? '+' : ''}{m.pnl_pct.toFixed(2)}%
              </span>
              <span className="text-muted num w-20 text-right shrink-0">{fmtDate(m.played_at)}</span>
            </div>
          ))}
        </div>
      </div>
    </div>
  )
}
