import { useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { api, setToken } from '../lib/api'
import { Logo } from '../components/Logo'

export default function LoginPage() {
  const nav = useNavigate()
  const [mode, setMode] = useState<'login' | 'register'>('login')
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [err, setErr] = useState('')
  const [busy, setBusy] = useState(false)

  async function submit(e: React.FormEvent) {
    e.preventDefault()
    setErr(''); setBusy(true)
    try {
      const r = mode === 'login'
        ? await api.login(username, password)
        : await api.register(username, password)
      setToken(r.token)
      nav('/')
    } catch (e: any) {
      setErr(e.message || '出错了')
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="h-full flex items-center justify-center p-4 relative overflow-auto">
      <div className="pointer-events-none absolute inset-x-0 top-0 h-72 bg-[radial-gradient(520px_240px_at_50%_0%,rgba(90,155,255,0.18),transparent_70%)]" />
      <form onSubmit={submit} className="relative w-full max-w-sm rounded-2xl border border-line bg-panel/90 p-6 space-y-4 shadow-[0_24px_60px_-24px_#000]">
        <div className="flex flex-col items-center gap-2.5">
          <Logo size={56} />
          <div className="text-2xl font-extrabold tracking-[0.08em]">RETICK</div>
          <div className="text-[10px] tracking-[0.16em] text-muted">5-MIN REPLAY · A-SHARE</div>
          <div className="text-xs text-muted pt-0.5">回到过去，用真实的 5 分钟 K 线练一局</div>
        </div>

        <div className="space-y-3">
          <div>
            <div className="label">用户名</div>
            <input className="input" value={username} onChange={e => setUsername(e.target.value)}
                   autoComplete="username" placeholder="2~20 个字符" />
          </div>
          <div>
            <div className="label">密码</div>
            <input className="input" type="password" value={password}
                   onChange={e => setPassword(e.target.value)}
                   autoComplete={mode === 'login' ? 'current-password' : 'new-password'}
                   placeholder="至少 6 位" />
          </div>
        </div>

        {err && <div className="text-sm text-up">{err}</div>}

        <button className="btn-primary w-full py-2" disabled={busy}>
          {busy ? '处理中…' : mode === 'login' ? '登录' : '注册并登录'}
        </button>

        <button type="button" className="text-xs text-muted hover:text-accent w-full text-center"
                onClick={() => { setMode(mode === 'login' ? 'register' : 'login'); setErr('') }}>
          {mode === 'login' ? '没有账号？注册一个' : '已有账号？去登录'}
        </button>
      </form>
    </div>
  )
}
