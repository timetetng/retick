const TOKEN_KEY = 'qg_token'

export function getToken(): string | null {
  return localStorage.getItem(TOKEN_KEY)
}
export function setToken(t: string | null) {
  if (t) localStorage.setItem(TOKEN_KEY, t)
  else localStorage.removeItem(TOKEN_KEY)
}

export interface LanServer { ip: string; port: number; title: string }
export interface LanStatus { hosting: number; ip: string; remote: string | null; username?: string | null }

/** 局域网联机（仅 App 内可用） */
export const lan = {
  status: () => tauriInvokeOrThrow()('lan_status') as Promise<LanStatus>,
  host: (title?: string) => tauriInvokeOrThrow()('lan_host', { title }) as Promise<{ ok: boolean; ip: string; port: number }>,
  stop: () => tauriInvokeOrThrow()('lan_stop') as Promise<{ ok: boolean }>,
  discover: () => tauriInvokeOrThrow()('lan_discover') as Promise<{ servers: LanServer[] }>,
  join: (addr: string, port?: number, username?: string) =>
    tauriInvokeOrThrow()('lan_join', { addr, port, username }) as Promise<{ ok: boolean; addr: string; username: string | null }>,
  leave: () => tauriInvokeOrThrow()('lan_leave') as Promise<{ ok: boolean }>,
}

function tauriInvokeOrThrow() {
  const invoke = tauriInvoke()
  if (!invoke) throw new Error('浏览器里不能用局域网联机')
  return invoke
}

/** 导出联机诊断日志，返回写到手机上的文件路径 */
export async function dumpLog(): Promise<string> {
  const invoke = tauriInvoke()
  if (!invoke) throw new Error('浏览器里没有日志')
  return (await invoke('dump_log')) as string
}

/** 选一个行情数据包导入（仅 App 内可用） */
export async function importPack(): Promise<{ bars_5m: number; bars_daily: number; symbols: number; codes: number; days: number }> {
  const invoke = tauriInvoke()
  if (!invoke) throw new Error('浏览器里不能导入数据包')
  const text = await invoke('import_pack')
  return JSON.parse(text)
}

/** App 里由内核注入；浏览器里没有 */
/**
 * 桥开销基准：连打空命令 ping，再连打一次 tick，量出
 * 「每次 invoke 的固定成本」与「一次真实请求的总耗时」。
 * 结果同时写进 logcat（[qgperf]）并返回可读文本。
 */
export async function perfProbe(saveId: number, code: string, period = 'm5', n = 30) {
  const invoke = tauriInvoke()
  if (!invoke) return '浏览器里没有桥，测不了'
  const t0 = performance.now()
  for (let i = 0; i < n; i++) await invoke('ping')
  const pingMs = (performance.now() - t0) / n
  const t1 = performance.now()
  for (let i = 0; i < 5; i++) {
    await invoke('api', {
      req: { method: 'POST', path: '/api/tick', token: getToken(),
        body: JSON.stringify({ save_id: saveId, code, period, count: 48, advance: false, pool: true, marks: true, trades: true }) },
    })
  }
  const tickMs = (performance.now() - t1) / 5
  const msg = `ping ${pingMs.toFixed(1)}ms/tick ${tickMs.toFixed(1)}ms (n=${n})`
  try { await invoke('dbg_log', { msg }) } catch { /* 忽略 */ }
  return msg
}

let _dlogN = 0
/** 前端诊断日志：写进 App 的环形日志，导出时一并带出来（浏览器里忽略） */
export function dlog(msg: string) {
  const invoke = tauriInvoke()
  if (!invoke) return
  try {
    Promise.resolve(invoke('dbg_log', { msg: `#${++_dlogN} ${msg}` })).catch(() => {})
  } catch { /* ignore */ }
}

function tauriInvoke(): ((cmd: string, args?: any) => Promise<any>) | null {
  const t = (window as any).__TAURI_INTERNALS__
  return t && typeof t.invoke === 'function' ? t.invoke.bind(t) : null
}

async function req<T>(path: string, opts: RequestInit = {}): Promise<T> {
  const method = (opts.method || 'GET').toUpperCase()
  const body = typeof opts.body === 'string' ? opts.body : null
  const token = getToken()

  let status: number
  let text: string

  const invoke = tauriInvoke()
  if (invoke) {
    // App：直接调内核里的服务，不走网络
    const r = await invoke('api', { req: { method, path: `/api${path}`, body, token } })
    status = r.status
    text = r.body
  } else {
    const headers: Record<string, string> = { ...(opts.headers as any) }
    if (body) headers['Content-Type'] = 'application/json'
    if (token) headers['Authorization'] = `Bearer ${token}`
    const res = await fetch(`/api${path}`, { ...opts, headers })
    status = res.status
    text = await res.text()
  }

  let data: any = null
  try { data = text ? JSON.parse(text) : null } catch { data = text }
  if (status < 200 || status >= 300) {
    // 只清「当前这次请求用的那个 token」：联机刚加入时，
    // 还在飞的旧请求会带着本机 token 打到房主那里得到 401，
    // 不能让它把刚换回来的房主 token 清掉，否则后面全是未登录。
    if (status === 401 && getToken() === token) setToken(null)
    const detail = data && typeof data === 'object' ? data.detail : null
    throw new Error(detail || `请求失败 ${status}`)
  }
  return data as T
}

export interface DataStatus {
  codes: number; bars: number; days: number; calendar: number; daily_bars: number
  symbols: number; start: string; end: string; ready: boolean; config_end: string
  /** 行情索引还在后台建（首次启动/刚导入大数据包），这段时间推进会很慢 */
  index_building?: boolean
}
export interface DataProgress {
  running: boolean; total: number; done: number; ok: number; failed: number
  current: string; message: string; codes_total: number
  started_at: string | null; finished_at: string | null; errors: string[]
  elapsed_sec: number; eta_sec: number | null
  updates: number; mode: string
}
export interface Presets {
  all: { code: string; name: string; board: string }[]
  presets: { key: string; label: string; desc: string; codes: string[] }[]
}

export const api = {
  dataStatus: () => req<DataStatus>('/data/status'),
  dataPresets: () => req<Presets>('/data/presets'),
  dataProgress: () => req<DataProgress>('/data/progress'),
  dataFetch: (body: { codes?: string[]; preset?: string; start?: string; end?: string }) =>
    req<DataProgress>('/data/fetch', { method: 'POST', body: JSON.stringify(body) }),
  dataUpdate: (body: { codes?: string[]; preset?: string; end?: string }) =>
    req<DataProgress>('/data/update', { method: 'POST', body: JSON.stringify(body) }),
  dataStop: () => req<{ ok: boolean }>('/data/stop', { method: 'POST' }),
  dataRebuild: () => req<{ ok: boolean; ticks: number }>('/data/calendar', { method: 'POST' }),
  register: (username: string, password: string) =>
    req<{ token: string; user: { id: number; username: string } }>('/register', {
      method: 'POST', body: JSON.stringify({ username, password }),
    }),
  login: (username: string, password: string) =>
    req<{ token: string; user: { id: number; username: string } }>('/login', {
      method: 'POST', body: JSON.stringify({ username, password }),
    }),
  logout: () => req('/logout', { method: 'POST' }),

  saves: () => req<{ saves: SaveRow[] }>('/saves'),
  createSave: (body: { name: string; start_date: string; days?: number; end_date?: string | null; initial_cash?: number }) =>
    req<{ save_id: number }>('/saves', { method: 'POST', body: JSON.stringify(body) }),
  deleteSave: (id: number) => req(`/saves/${id}`, { method: 'DELETE' }),
  saveDetail: (id: number) => req<SaveDetail>(`/saves/${id}`),

  advance: (id: number) =>
    req<{ ts: string; fills: Fill[]; nav: Account }>(`/saves/${id}/advance`, { method: 'POST' }),
  /**
   * 一次拿到推进后需要的全部数据。
   *
   * App 里每次请求都要过一次 Tauri invoke 桥，一根 tick 拆成
   * advance/detail/chart/quote/pool/indices 六次来回，固定开销叠起来就是一秒，
   * 所以合并成一个请求。
   */
  tick: (body: TickBody) => req<TickResp>('/tick', { method: 'POST', body: JSON.stringify(body) }),
  report: (id: number) => req<Report>(`/saves/${id}/report`),
  settle: (id: number) => req<Report>(`/saves/${id}/settle`, { method: 'POST' }),

  klines: (saveId: number, code: string, count = 240) =>
    req<{ code: string; bars: Bar[] }>(`/market/klines?save_id=${saveId}&code=${code}&count=${count}`),
  pool: (saveId: number, q = '') =>
    req<{ pool: PoolRow[]; total: number; pool_size: number | null }>(
      `/market/pool?save_id=${saveId}&q=${encodeURIComponent(q)}`),
  search: (q: string, saveId?: number) =>
    req<{ results: SymbolRow[] }>(`/market/search?q=${encodeURIComponent(q)}${saveId ? `&save_id=${saveId}` : ''}`),

  chart: (saveId: number, code: string, period: string, count = 120) =>
    req<{ code: string; period: string; date: string; synthetic: boolean; bars: ChartBar[] }>(
      `/market/chart?save_id=${saveId}&code=${code}&period=${period}&count=${count}`),
  indices: (saveId: number) =>
    req<{ date: string; indices: IndexQuote[] }>(`/market/indices?save_id=${saveId}`),
  stats: (saveId: number) =>
    req<MarketStats>(`/market/stats?save_id=${saveId}`),
  quote: (saveId: number, code: string) =>
    req<Quote>(`/market/quote?save_id=${saveId}&code=${code}`),
  marks: (saveId: number, code?: string) =>
    req<{ marks: TradeMark[]; holdings: Holding[] }>(
      `/saves/${saveId}/marks${code ? `?code=${code}` : ''}`),

  order: (saveId: number, body: OrderBody) =>
    req<{ order_id: number; frozen: number }>(`/saves/${saveId}/orders`, {
      method: 'POST', body: JSON.stringify(body),
    }),
  cancel: (saveId: number, orderId: number) =>
    req(`/saves/${saveId}/orders/${orderId}`, { method: 'DELETE' }),
  orders: (saveId: number, status?: string) =>
    req<{ orders: OrderRow[] }>(`/saves/${saveId}/orders${status ? `?status=${status}` : ''}`),
  trades: (saveId: number) => req<{ trades: TradeRow[] }>(`/saves/${saveId}/trades`),

  watch: (saveId: number) => req<{ watch: WatchItem[]; date: string }>(`/saves/${saveId}/watch`),
  addWatch: (saveId: number, code: string) => req(`/saves/${saveId}/watch/${code}`, { method: 'POST' }),
  removeWatch: (saveId: number, code: string) => req(`/saves/${saveId}/watch/${code}`, { method: 'DELETE' }),

  // ===== 账号 =====
  me: () => req<Profile>('/me'),
  updateMe: (body: { nickname?: string; avatar?: string }) =>
    req<Profile>('/me', { method: 'POST', body: JSON.stringify(body) }),
  myMatches: (limit = 20) => req<{ matches: MatchRecord[] }>(`/me/matches?limit=${limit}`),
  /** 本机账号信息，联机前取出来发给房主 */
  selfPayload: () => req<SelfPayload>('/me/self'),
  /** 把本机账号同步到房主库里，换回房主签发的 token */
  accountSync: (body: SyncBody) =>
    req<{ token: string; user: { id: number; username: string; nickname: string; avatar: string } }>(
      '/account/sync', { method: 'POST', body: JSON.stringify(body) }),

  // ===== 联机对战 =====
  games: () => req<{ games: GameRow[] }>('/games'),
  createGame: (body: CreateGameBody) =>
    req<GameDetail>('/games', { method: 'POST', body: JSON.stringify(body) }),
  gameDetail: (id: number) => req<GameDetail>(`/games/${id}`),
  joinGame: (id: number) => req<GameDetail>(`/games/${id}/join`, { method: 'POST', body: '{}' }),
  joinGameByCode: (invite_code: string) =>
    req<GameDetail>('/games/join', { method: 'POST', body: JSON.stringify({ invite_code }) }),
  /** 房主解散还没开始的房间 */
  deleteGame: (id: number) => req<{ ok: boolean }>(`/games/${id}`, { method: 'DELETE' }),
  startGame: (id: number) => req<GameDetail>(`/games/${id}/start`, { method: 'POST', body: '{}' }),
  gameAdvance: (id: number) =>
    req<{ ts: string; fills: Fill[]; done?: boolean; settled?: boolean; nav: Account }>(`/games/${id}/advance`, { method: 'POST', body: '{}' }),
  gameState: (id: number) => req<GameState>(`/games/${id}/state`),
  /** 观战：看某个玩家的实时视角（服务端已按 min(双方 tick) 裁剪） */
  gameWatch: (id: number, userId: number, period: string, count?: number) =>
    req<any>(`/games/${id}/watch?user_id=${userId}&period=${period}&count=${count ?? 48}`),
  /**
   * 联机的一体化推进：推进 + 状态 + 图 + 报价 + 指数 + 股票池 + 买卖点 + 成交。
   * 和单机 tick 同理，拆成多次调用会被人机桥的固定开销吃掉。
   */
  gameTick: (id: number, body: TickBody) =>
    req<GameTickResp>(`/games/${id}/tick`, { method: 'POST', body: JSON.stringify(body) }),
  gameMarks: (id: number) => req<{ marks: GameMark[]; my_ts: string }>(`/games/${id}/marks`),
  gameResult: (id: number) => req<GameResult>(`/games/${id}/result`),
  replay: (id: number) => req<any>(`/games/${id}/replay`),
  /** 结算回放：5 分钟收盘价曲线（截到最后一笔成交） */
  gamePrice5m: (id: number) =>
    req<{ code: string; name: string; start_ts: string; end_ts: string; bars: { ts: string; close: number }[] }>(`/games/${id}/price5m`),
  gameBars: (id: number) => req<{ bars: ChartBar[] }>(`/games/${id}/bars`),
  settleGame: (id: number) => req<{ ok: boolean }>(`/games/${id}/settle`, { method: 'POST', body: '{}' }),
}

export interface Profile {
  id: number; username: string; nickname: string; avatar: string
  matches: number; wins: number; avg_pnl_pct: number; best_rank: number | null
}
export interface MatchRecord {
  game_id: number; code: string; title: string
  rank: number; final_nav: number; pnl_pct: number; days: number; played_at: string
}
export interface SelfPayload {
  username: string; nickname: string; avatar: string
}
/** 联机加入时推给房主的身份信息：只按用户名认人，不带密码 */
export type SyncBody = SelfPayload
export interface GameRow {
  id: number; title: string; code: string; name: string; status: string
  start_date: string; end_date: string; time_limit_sec: number
  members: number; joined: boolean; host_user_id: number; invite_code: string
  initial_cash?: number; masked?: boolean
}
export interface GameMember {
  user_id: number; username: string; save_id: number; joined_at: string
  nickname?: string; avatar?: string
}
export interface GameDetail {
  id: number; title: string; code: string; name: string; status: string
  start_date: string; end_date: string; time_limit_sec: number
  members: GameMember[]; host_user_id: number; invite_code: string
  my_save_id: number | null; is_host: boolean; remaining_sec: number | null
  member_count: number; initial_cash?: number; masked?: boolean; board?: string
}
export interface CreateGameBody {
  title: string; code?: string | null; start_date: string
  end_date?: string | null; days?: number | null; time_limit_sec: number
  initial_cash?: number
}
export interface GamePlayer {
  user_id: number; username: string; nickname?: string; avatar?: string; me: boolean; ts: string; tick_date: string
  nav: number; pnl: number; pnl_pct: number; today_pnl?: number; today_pnl_pct?: number
  month_pnl?: number; month_pnl_pct?: number; position_pnl?: number; position_pnl_pct?: number
  positions: Position[]; ahead_of_me?: boolean; finished?: boolean
}
export interface GameState {
  game: {
    id: number; title: string; code: string; name: string; status: string
    start_date: string; end_date: string; time_limit_sec: number
    member_count: number; is_host: boolean; my_save_id: number | null
    initial_cash?: number; masked?: boolean; board?: string
  }
  remaining_sec: number | null
  my_ts: string | null
  players: GamePlayer[]
  settled: boolean
}
export interface GameMark {
  ts: string; code: string; side: string; price: number; qty: number
  fee: number; eff_price: number; user_id: number; username: string; me: boolean
  nickname?: string; avatar?: string
}
export interface GameResult {
  game: GameDetail
  board: { user_id: number; username: string; nickname?: string; avatar?: string
           nav: number; pnl: number; pnl_pct: number;
           me: boolean; rank: number; days?: number; annual_pct?: number }[]
}

export interface SaveRow {
  id: number; name: string; start_ts: string; current_ts: string; date: string
  initial_cash: number; cash: number; frozen_cash: number
  status: string; nav: number; pnl_pct: number; created_at: string
  end_date?: string | null
}
export interface Account {
  save_id: number; name: string; ts: string; date: string
  initial_cash: number; cash: number; frozen_cash: number; market_value: number
  nav: number; pnl: number; pnl_pct: number; status: string
  today_pnl?: number; today_pnl_pct?: number
  month_pnl?: number; month_pnl_pct?: number
  position_pnl?: number; position_pnl_pct?: number
  positions: Position[]
}
export interface Position {
  code: string; name: string; qty: number; avail_qty: number
  cost: number; last: number; market_value: number; pnl: number; pnl_pct: number
}
export interface Bar {
  ts: string; open: number; high: number; low: number; close: number; volume: number; amount: number
}
export interface OrderRow {
  id: number; code: string; name: string; side: string; order_type: string
  price: number | null; qty: number; filled_qty: number; status: string
  created_ts: string; reject_reason?: string
  trigger_kind?: string | null; trigger_value?: number | null
  exec_kind?: string | null; exec_price?: number | null
}
export interface TradeRow {
  id: number; code: string; name: string; side: string; price: number; qty: number
  amount: number; fee: number; ts: string
}
export interface Fill { order_id: number; code: string; side: string; price: number; qty: number; reason: string }
export interface PoolRow { code: string; name: string; last: number | null; chg: number | null }
export interface WatchItem {
  code: string; name: string; added_at: string
  quote: Quote | null
  bars: ChartBar[]
}
export interface Quote {
  code: string
  ts?: string
  last?: number
  open?: number
  high?: number
  low?: number
  prev_close?: number
  chg?: number
  chg_pct?: number
  volume?: number
  amount?: number
  volume_ratio?: number | null
}

export interface ChartBar {
  ts?: string; date?: string; open?: number; high?: number; low?: number
  close: number; volume?: number; amount?: number; pct?: number
  /** 还没走到的槽位，横轴占位用 */
  blank?: boolean
}
export interface TradeMark {
  owner_color?: string
  owner_label?: string
  owner_id?: number
  ts: string; code: string; name: string; side: string
  price: number; qty: number; fee: number; eff_price: number
}
export interface Holding {
  code: string; name: string; qty: number; avail_qty: number
  cost: number; updated_ts: string
}
export interface IndexQuote { code: string; name: string; kind: string; close: number; pct: number; date: string }
export interface RankItem {
  code: string; name: string; last: number; pct: number; amount: number
  limit_up: boolean; limit_down: boolean
}
export interface MarketStats {
  date: string; preopen?: boolean
  up: number; down: number; flat: number
  limit_up: number; limit_down: number; total: number
  gainers: RankItem[]; losers: RankItem[]
  limit_up_list: RankItem[]; limit_down_list: RankItem[]; amount_top: RankItem[]
}
export interface SymbolRow { code: string; name: string; board: string; type: string }
export interface TickBody {
  save_id: number
  code: string
  period?: string
  count?: number
  /** 顺带推进一根 */
  advance?: boolean
  pool?: boolean
  marks?: boolean
  trades?: boolean
}
export interface TickResp {
  advance: { ts: string; fills: Fill[]; nav: Account; done?: boolean; settled?: boolean } | null
  detail: SaveDetail
  chart: { code: string; period: string; date: string; synthetic: boolean; bars: ChartBar[] }
  quote: Quote
  indices: { date: string; indices: IndexQuote[] }
  pool: { pool: PoolRow[]; total: number; pool_size: number | null } | null
  marks: { marks: TradeMark[]; holdings: Holding[] } | null
  trades: { trades: TradeRow[] } | null
}
export interface GameTickResp extends TickResp {
  game_marks: { marks: GameMark[]; my_ts: string }
  state: GameState
}
export interface SaveDetail {
  save: SaveRow & { start_ts: string; current_ts: string }
  account: Account
  orders: OrderRow[]
  ticks: number | null
  preopen?: boolean
  range: { min: string; max: string }
}
export interface ClosedTrade {
  code: string; name: string; buy_ts: string; sell_ts: string; buy_price: number
  sell_price: number; qty: number; pnl: number; pnl_pct: number
}
export interface Report {
  save: { id: number; name: string; start: string; current: string; status: string }
  summary: {
    initial_cash: number; nav: number; total_return: number; annual_return: number
    max_drawdown: number; trade_count: number; win_rate: number
    profit_loss_ratio: number; total_fee: number; days: number
  }
  nav_series: { ts: string; nav: number }[]
  bench: { hs300?: { date: string; value: number }[]; equal?: { date: string; value: number }[] }
  closed_trades: ClosedTrade[]
}
export interface OrderBody {
  code: string; side: string; order_type: string; price: number | null; qty: number
  trigger_kind?: string | null; trigger_value?: number | null
  exec_kind?: string | null; exec_price?: number | null
}
