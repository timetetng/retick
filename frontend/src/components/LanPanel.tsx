import { useCallback, useEffect, useState } from 'react'
import { api, dumpLog, getToken, lan, setToken, type LanServer, type LanStatus } from '../lib/api'
import { toast } from './Toaster'

/**
 * 局域网联机面板。
 *
 * 房主：点「开房」后本机把内置服务挂到 0.0.0.0 的随机端口，并应答 UDP 广播，
 * 面板显示「IP:端口」给朋友手输。
 * 加入方：点「扫描」走广播找房主，或直接手输 IP；加入后本机所有 API 请求
 * 都转发给房主那台机器，本地库不参与。
 */
export default function LanPanel({ onChanged }: { onChanged?: () => void }) {
  const [status, setStatus] = useState<LanStatus | null>(null)
  const [servers, setServers] = useState<LanServer[]>([])
  const [manual, setManual] = useState('')
  const [busy, setBusy] = useState('')
  const [err, setErr] = useState('')
  const [unsupported, setUnsupported] = useState(false)

  const refresh = useCallback(async () => {
    try {
      setStatus(await lan.status())
    } catch {
      setUnsupported(true)
    }
  }, [])

  useEffect(() => { refresh() }, [refresh])

  async function doHost() {
    setErr(''); setBusy('host')
    try {
      const r = await lan.host()
      await refresh()
      toast('房间已开', `${r.ip}:${r.port}，让朋友在「加入」里填这个地址`)
    } catch (e: any) { setErr(e.message) } finally { setBusy('') }
  }

  async function doStop() {
    setErr(''); setBusy('stop')
    try {
      await lan.stop()
      setStatus(await lan.status())
      onChanged?.()
      toast('已关闭房间')
    } catch (e: any) { setErr(e.message) } finally { setBusy('') }
  }

  async function doScan() {
    setErr(''); setBusy('scan')
    try {
      const r = await lan.discover()
      setServers(r.servers)
      if (!r.servers.length) setErr('没扫到房间，确认朋友已经开房、连的是同一个 WiFi')
    } catch (e: any) { setErr(e.message) } finally { setBusy('') }
  }

  async function doJoin(addr: string, port?: number) {
    setErr(''); setBusy('join')
    try {
      // 身份只用本机的用户名：房主按用户名认人，不校验密码、不发新 token，
      // 也就没有「换 token 期间旧请求 401」这类问题。
      const me = await api.selfPayload().catch(() => null)
      if (!me) throw new Error('请先在本地登录，再加入房间')
      const local = getToken()
      const r = await lan.join(addr, port, me.username)
      if (local) localStorage.setItem('qg_local_token', local)
      toast('已加入房间', `${r.addr}，以「${me.nickname || me.username}」参战`)
      await refresh()
      onChanged?.()
    } catch (e: any) { setErr(e.message) } finally { setBusy('') }
  }

  async function doLeave() {
    setErr(''); setBusy('leave')
    try {
      await lan.leave()
      const back = localStorage.getItem('qg_local_token')
      if (back) { setToken(back); localStorage.removeItem('qg_local_token') }
      else setToken(null)
      await refresh()
      onChanged?.()
      toast('已回到本地模式')
    } catch (e: any) { setErr(e.message) } finally { setBusy('') }
  }

  if (unsupported) {
    return (
      <div className="card p-3 text-xs text-muted">
        局域网联机只能在 App 里使用（浏览器里没有网络权限）
      </div>
    )
  }

  const hosting = !!status?.hosting
  const joined = !!status?.remote

  return (
    <div className="card p-3 space-y-2 text-xs">
      <div className="flex items-center justify-between">
        <div className="font-medium text-sm">局域网联机</div>
        <span className={`text-[11px] ${joined ? 'text-down' : hosting ? 'text-accent' : 'text-muted'}`}>
          {joined ? `已加入 ${status!.remote}` : hosting ? '我是房主' : '本地模式'}
        </span>
      </div>

      {err && <div className="text-up">{err}</div>}

      {joined ? (
        <div className="space-y-2">
          <div className="text-muted leading-5">
            现在所有数据都来自房主 <span className="num">{status!.remote}</span>，
            账号和存档也用房主的库。
          </div>
          <button className="btn-ghost w-full" disabled={busy === 'leave'} onClick={doLeave}>
            {busy === 'leave' ? '断开中…' : '断开，回到本地'}
          </button>
        </div>
      ) : (
        <>
          <div className="rounded border border-line/60 p-2 space-y-1.5">
            <div className="flex items-center gap-2">
              <span className="text-muted shrink-0 w-16">当房主</span>
              {hosting ? (
                <>
                  <span className="num flex-1">{status!.ip}:{status!.hosting}</span>
                  <button className="btn-ghost !px-2 !py-1" disabled={busy === 'stop'} onClick={doStop}>
                    关闭
                  </button>
                </>
              ) : (
                <>
                  <span className="flex-1 text-muted">开房后朋友才能连进来</span>
                  <button className="btn-primary !px-3 !py-1" disabled={busy === 'host'} onClick={doHost}>
                    {busy === 'host' ? '开启中…' : '开房'}
                  </button>
                </>
              )}
            </div>
            {hosting && (
              <div className="text-[11px] text-muted leading-4">
                建房、开局都在你手机上跑。请在系统设置里把这 App 的电池策略改成
                <span className="text-accent">「无限制」</span>（部分机型需再开悬浮窗权限），
                否则切后台或锁屏时会被系统回收，朋友会掉线。
              </div>
            )}
            {!hosting && (
              <div className="text-[11px] text-muted leading-4">
                开房前先去系统设置把电池策略设为「无限制」，联机才不会被杀。
              </div>
            )}
          </div>

          <div className="rounded border border-line/60 p-2 space-y-1.5">
            <div className="flex items-center gap-2">
              <span className="text-muted shrink-0 w-16">加入</span>
              <button className="btn-ghost !px-2 !py-1 shrink-0" disabled={busy === 'scan'} onClick={doScan}>
                {busy === 'scan' ? '扫描中…' : '扫描'}
              </button>
              <input className="input !py-1 !text-xs num flex-1" placeholder="或手输 192.168.1.5:端口"
                     value={manual} onChange={e => setManual(e.target.value)} />
              <button className="btn-primary !px-3 !py-1 shrink-0" disabled={busy === 'join' || !manual.trim()}
                      onClick={() => doJoin(manual.trim())}>
                连
              </button>
            </div>
            {servers.length > 0 && (
              <div className="space-y-1">
                {servers.map(s => (
                  <button key={`${s.ip}:${s.port}`}
                          className="w-full flex items-center gap-2 rounded px-2 py-1 hover:bg-line/40 border border-line/50"
                          onClick={() => doJoin(s.ip, s.port)} disabled={busy === 'join'}>
                    <span className="num flex-1 text-left">{s.ip}:{s.port}</span>
                    <span className="text-muted truncate max-w-[8rem]">{s.title}</span>
                    <span className="text-accent">加入</span>
                  </button>
                ))}
              </div>
            )}
          </div>

          <div className="pt-1">
            <button className="text-[11px] text-muted hover:text-accent underline"
                    onClick={async () => {
                      try {
                        const p = await dumpLog()
                        toast('日志已导出', p)
                      } catch (e: any) { toast('导出失败', e.message, 'err') }
                    }}>
              联机出问题？导出诊断日志
            </button>
          </div>
        </>
      )}
    </div>
  )
}
