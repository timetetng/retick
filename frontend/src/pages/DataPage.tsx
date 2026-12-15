import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { api, importPack, type DataProgress, type DataStatus, type Presets } from '../lib/api'
import { toast } from '../components/Toaster'

/** 秒 → “1 小时 23 分” */
function fmtDur(sec: number | null | undefined): string {
  if (sec == null || !isFinite(sec) || sec <= 0) return '—'
  const s = Math.round(sec)
  const h = Math.floor(s / 3600)
  const m = Math.floor((s % 3600) / 60)
  if (h > 0) return `${h} 小时 ${m} 分`
  if (m > 0) return `${m} 分 ${s % 60} 秒`
  return `${s} 秒`
}

/** 数据准备页：选预设/个股 → 后台串行下载 5 分钟线 → 重建交易日历 */
export default function DataPage() {
  const nav = useNavigate()
  const [st, setSt] = useState<DataStatus | null>(null)
  const [pr, setPr] = useState<DataProgress | null>(null)
  const [ps, setPs] = useState<Presets | null>(null)
  const [picked, setPicked] = useState<Set<string>>(new Set())
  const [custom, setCustom] = useState('')
  const [start, setStart] = useState('2025-04-17')
  const [end, setEnd] = useState('2026-12-10')
  const [q, setQ] = useState('')
  const [err, setErr] = useState('')
  const [importing, setImporting] = useState(false)
  const [updating, setUpdating] = useState(false)
  const timer = useRef<number | null>(null)

  const loadStatus = useCallback(async () => {
    try {
      const [s, p] = await Promise.all([api.dataStatus(), api.dataProgress()])
      setSt(s); setPr(p)
      if (!end && s.config_end) setEnd(s.config_end)
    } catch (e: any) { setErr(e.message) }
  }, [end])

  useEffect(() => { loadStatus() }, [loadStatus])

  useEffect(() => {
    api.dataPresets().then(setPs).catch((e: any) => setErr(e.message))
  }, [])

  // 下载中每 2 秒刷进度
  useEffect(() => {
    if (!pr?.running) return
    timer.current = window.setInterval(async () => {
      try { setPr(await api.dataProgress()) } catch { /* 忽略一次失败 */ }
    }, 2000)
    return () => { if (timer.current) window.clearInterval(timer.current) }
  }, [pr?.running])

  // 从“下载中”变成“已结束”：刷新库状态并弹通知
  const wasRunning = useRef(false)
  useEffect(() => {
    if (pr?.running) { wasRunning.current = true; return }
    if (wasRunning.current && pr) {
      wasRunning.current = false
      loadStatus()
      const ok = pr.ok, bad = pr.failed
      const label = pr.mode === 'update' ? '数据更新' : '数据下载'
      if (bad > 0) {
        toast(`${label}结束`, `成功 ${ok} 只，失败 ${bad} 只`, 'err')
      } else if (pr.mode === 'update') {
        toast('数据已更新到最新', `${pr.updates} 只股票补齐了新行情`)
      } else {
        toast('数据下载完成', `${ok} 只已入库，可以回存档建局了`)
      }
    }
  }, [pr, loadStatus])

  const list = useMemo(() => {
    const all = ps?.all || []
    const kw = q.trim()
    if (!kw) return all.slice(0, 100)
    return all.filter(s => s.code.includes(kw) || s.name.includes(kw)).slice(0, 100)
  }, [ps, q])

  function toggle(code: string) {
    setPicked(p => {
      const n = new Set(p)
      if (n.has(code)) n.delete(code); else n.add(code)
      return n
    })
  }

  function pickPreset(key: string) {
    const g = ps?.presets.find(x => x.key === key)
    if (g) setPicked(new Set(g.codes))
  }

  const customCodes = custom.split(/[\s,，;；]+/).map(s => s.trim()).filter(Boolean)
  const codes = useMemo(
    () => Array.from(new Set([...picked, ...customCodes])),
    [picked, custom],
  )

  async function startFetch() {
    setErr('')
    if (!codes.length) { setErr('先勾选或填一些股票代码'); return }
    try {
      setPr(await api.dataFetch({ codes, start, end }))
      toast('开始下载', `${codes.length} 只，串行拉取 5 分钟线`)
    } catch (e: any) { setErr(e.message) }
  }

  async function stopFetch() {
    try { await api.dataStop(); setPr(await api.dataProgress()) } catch (e: any) { setErr(e.message) }
  }

  async function doImport() {
    setErr('')
    setImporting(true)
    try {
      const r = await importPack()
      await loadStatus()
      toast('导入完成', `${r.codes} 只股票，${r.days} 个交易日，${r.bars_5m.toLocaleString()} 根 5 分钟线`)
    } catch (e: any) {
      if (!String(e?.message || e).includes('没有选择文件')) setErr(e.message || String(e))
    } finally { setImporting(false) }
  }

  async function doUpdate() {
    setErr('')
    setUpdating(true)
    try {
      setPr(await api.dataUpdate({}))
      toast('开始更新', '给库里已有的股票补最新行情')
    } catch (e: any) { setErr(e.message) } finally { setUpdating(false) }
  }

  async function rebuild() {
    setErr('')
    try {
      await api.dataRebuild(); await loadStatus()
      toast('交易日历已重建')
    } catch (e: any) { setErr(e.message) }
  }

  const pctDone = pr && pr.total > 0 ? Math.min(100, Math.round((pr.done / pr.total) * 100)) : 0

  return (
    <div className="max-w-4xl mx-auto p-3 sm:p-4 space-y-3">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div>
          <div className="text-xl font-bold whitespace-nowrap">数据准备</div>
          <div className="text-xs text-muted">
            从 baostock 拉真实的 5 分钟历史行情到本地库。下载在后台跑，可以关掉这个页面。
          </div>
        </div>
        <button className="btn-ghost shrink-0" onClick={() => nav('/')}>回存档</button>
      </div>

      {err && <div className="text-sm text-up">{err}</div>}

      {/* 当前数据 */}
      <div className="card p-3 space-y-1">
        <div className="text-sm font-medium">当前数据</div>
        {st ? (
          <div className="text-xs text-muted leading-5">
            股票 <b className="text-slate-200">{st.codes}</b> 只 ·
            5 分钟 <b className="text-slate-200">{st.bars.toLocaleString()}</b> 根 ·
            交易日 <b className="text-slate-200">{st.days}</b> 天 ·
            日线 <b className="text-slate-200">{st.daily_bars.toLocaleString()}</b> 条
            {st.start && <> · 范围 <span className="num">{st.start} ~ {st.end}</span></>}
            <div className={st.ready ? 'text-down mt-0.5' : 'text-up mt-0.5'}>
              {st.ready ? '可以开始游戏了' : '还没有可用数据，先下载一些'}
            </div>
          </div>
        ) : <div className="text-xs text-muted">读取中…</div>}
      </div>

      {/* 进度 */}
      {pr && (pr.running || pr.total > 0) && (
        <div className="card p-3 space-y-2">
          <div className="flex items-center justify-between text-sm">
            <span>{pr.running ? (pr.message || '下载中…') : '已结束'}{pr.running && pr.mode === 'update' ? '（补最新）' : ''}</span>
            <span className="num text-xs text-muted">
              {pr.done}/{pr.total} · 成功 {pr.ok} · 失败 {pr.failed}
            </span>
          </div>
          <div className="h-2 rounded bg-line/60 overflow-hidden">
            <div className="h-full bg-accent transition-all" style={{ width: pctDone + '%' }} />
          </div>
          <div className="flex flex-wrap gap-x-4 text-xs text-muted num">
            <span>{pctDone}%</span>
            <span>已用 {fmtDur(pr.elapsed_sec)}</span>
            <span>{pr.running ? `剩余约 ${fmtDur(pr.eta_sec)}` : '用时 ' + fmtDur(pr.elapsed_sec)}</span>
            {pr.running && pr.current && <span>正在拉 {pr.current}</span>}
          </div>
          {pr.errors.length > 0 && (
            <details className="text-[11px] text-muted">
              <summary className="cursor-pointer">最近错误 {pr.errors.length} 条</summary>
              <ul className="mt-1 space-y-0.5 num">{pr.errors.map((e, i) => <li key={i}>{e}</li>)}</ul>
            </details>
          )}
          {pr.running && <button className="btn-ghost w-full" onClick={stopFetch}>停止下载</button>}
        </div>
      )}

      {/* 选股 */}
      <div className="card p-3 space-y-2">
        <div className="flex items-center justify-between">
          <div className="text-sm font-medium">选股票</div>
          <span className="num text-xs text-muted">共 {ps?.all.length ?? '—'} 只可选</span>
        </div>

        <div className="grid grid-cols-2 sm:grid-cols-4 gap-2">
          {(ps?.presets || []).map(g => (
            <button key={g.key}
                    className="card p-2 text-left hover:border-accent/60 border border-line/60"
                    onClick={() => pickPreset(g.key)}>
              <div className="text-xs font-medium">{g.label}</div>
              <div className="text-[11px] text-muted leading-4">{g.desc}</div>
            </button>
          ))}
        </div>

        <div>
          <input className="input" placeholder="自定义代码，逗号或空格分隔，如 600036 000858"
                 value={custom} onChange={e => setCustom(e.target.value)} />
        </div>

        <input className="input" placeholder="搜索代码/名称" value={q} onChange={e => setQ(e.target.value)} />
        <div className="h-56 overflow-y-auto border border-line/60 rounded divide-y divide-line/30">
          {list.map(s => (
            <label key={s.code} className="flex items-center gap-2 px-2 py-1 text-xs cursor-pointer hover:bg-line/30">
              <input type="checkbox" checked={picked.has(s.code)} onChange={() => toggle(s.code)} />
              <span className="num text-muted w-14">{s.code}</span>
              <span className="flex-1 truncate">{s.name}</span>
            </label>
          ))}
          {!list.length && <div className="p-3 text-xs text-muted">没有匹配</div>}
        </div>

        <div className="flex flex-wrap items-end gap-2 text-xs">
          <label className="flex flex-col gap-1">
            <span className="text-muted">开始日期</span>
            <input className="input !w-32 num" value={start} onChange={e => setStart(e.target.value)} />
          </label>
          <label className="flex flex-col gap-1">
            <span className="text-muted">结束日期</span>
            <input className="input !w-32 num" value={end} onChange={e => setEnd(e.target.value)} />
          </label>
          <div className="flex-1" />
          <div className="num text-muted">
            已选 <b className="text-slate-200">{codes.length}</b> 只
            <span className="ml-1">（约 {fmtDur(codes.length * 42)}）</span>
          </div>
        </div>

        <div className="flex gap-2">
          <button className="btn-primary flex-1" disabled={!!pr?.running || !codes.length} onClick={startFetch}>
            {pr?.running ? '下载中…' : '开始下载'}
          </button>
          <button className="btn-ghost" onClick={() => setPicked(new Set())}>清空</button>
          <button className="btn-ghost" onClick={rebuild} title="手动导入数据后用它重建交易日历">重建日历</button>
        </div>

        <div className="flex flex-wrap gap-2">
          <button className="btn-ghost text-xs flex-1" disabled={importing || !!pr?.running}
                  onClick={doImport}>
            {importing ? '导入中…' : '导入数据包'}
          </button>
          <button className="btn-ghost text-xs flex-1" disabled={updating || !!pr?.running}
                  onClick={doUpdate}>
            {updating ? '更新中…' : '更新数据到最新'}
          </button>
        </div>
      </div>

      <div className="text-[11px] text-muted">
        单只股票约 30~60 秒（baostock 只能串行）。先下热门 10 只就能玩；下载完成后回存档页建局即可。
      </div>
    </div>
  )
}
