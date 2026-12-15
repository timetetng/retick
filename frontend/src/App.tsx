import { useEffect } from 'react'
import { Navigate, Route, Routes } from 'react-router-dom'
import LoginPage from './pages/LoginPage'
import SavesPage from './pages/SavesPage'
import TradePage from './pages/TradePage'
import WatchPage from './pages/WatchPage'
import ReportPage from './pages/ReportPage'
import MarketPage from './pages/MarketPage'
import HoldingsPage from './pages/HoldingsPage'
import GamesPage from './pages/GamesPage'
import GameLobbyPage from './pages/GameLobbyPage'
import GamePlayPage from './pages/GamePlayPage'
import GameResultPage from './pages/GameResultPage'
import DataPage from './pages/DataPage'
import AccountPage from './pages/AccountPage'
import { api, getToken, perfProbe } from './lib/api'
import Toaster from './components/Toaster'

/**
 * 启动后自测一次桥开销：ping 连打 30 次量固定成本，
 * 再打 5 次 tick 量真实请求，结果写 logcat（[qgperf]）。
 * 真机上拿不到控制台，只能这样看数据。
 */
function useStartupBench() {
  useEffect(() => {
    if (!(window as any).__TAURI_INTERNALS__) return
    if (!getToken()) return
    const t = setTimeout(async () => {
      try {
        const { saves } = await api.saves()
        const s = saves?.[0]
        if (!s) return
        const d = await api.saveDetail(s.id)
        const code = (d as any)?.account?.positions?.[0]?.code
          || (await api.pool(s.id)).pool?.[0]?.code
        if (!code) return
        await perfProbe(s.id, code, 'm5', 30)
      } catch { /* 自测失败不影响使用 */ }
    }, 2500)
    return () => clearTimeout(t)
  }, [])
}

function Guard({ children }: { children: React.ReactNode }) {
  if (!getToken()) return <Navigate to="/login" replace />
  return <>{children}</>
}

export default function App() {
  useStartupBench()
  return (
    <>
    <Toaster />
    <Routes>
      <Route path="/login" element={<LoginPage />} />
      <Route path="/" element={<Guard><SavesPage /></Guard>} />
      <Route path="/trade/:id" element={<Guard><TradePage /></Guard>} />
      <Route path="/watch/:id" element={<Guard><WatchPage /></Guard>} />
      <Route path="/market/:id" element={<Guard><MarketPage /></Guard>} />
      <Route path="/holdings/:id" element={<Guard><HoldingsPage /></Guard>} />
      <Route path="/report/:id" element={<Guard><ReportPage /></Guard>} />
      <Route path="/games" element={<Guard><GamesPage /></Guard>} />
      <Route path="/games/:id/lobby" element={<Guard><GameLobbyPage /></Guard>} />
      <Route path="/games/:id/play" element={<Guard><GamePlayPage /></Guard>} />
      <Route path="/games/:id/result" element={<Guard><GameResultPage /></Guard>} />
      <Route path="/data" element={<Guard><DataPage /></Guard>} />
      <Route path="/account" element={<Guard><AccountPage /></Guard>} />
      <Route path="*" element={<Navigate to="/" replace />} />
    </Routes>
    </>
  )
}
