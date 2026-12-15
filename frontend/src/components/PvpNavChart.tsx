import { useEffect, useRef } from 'react'
import * as echarts from 'echarts'

export interface PvpSeries {
  username: string
  me?: boolean
  series: { ts: string; nav: number }[]
  /** 5 分钟粒度的净值曲线（截到最后一笔成交）；没有就用 series 兜底 */
  series5m?: { ts: string; nav: number }[]
  pnl_pct: number
}

const COLORS = ['#4d8dff', '#ff4d4f', '#f0b429', '#c86bfa', '#00c48c', '#ff9f43']

/**
 * 联机回放：各玩家净值曲线（归一为百分比）。
 * 横轴用 5 分钟时间刻度——按天看太平，看不出过程中的起伏。
 * 每人只画到自己最后一笔成交，后面留空（不铺满整个区间）。
 */
export function PvpNavChart({ players, bench, bench5m, index5m, height = 260 }: {
  players: PvpSeries[]
  bench?: { date: string; value: number }[]
  /** 5 分钟粒度的基准曲线（和净值同刻度） */
  bench5m?: { ts: string; value: number }[]
  /** 上证指数 5 分钟归一曲线（value=1.0 起） */
  index5m?: { ts: string; value: number }[]
  height?: number
}) {
  const ref = useRef<HTMLDivElement>(null)
  const chart = useRef<echarts.ECharts | null>(null)

  useEffect(() => {
    if (!ref.current) return
    chart.current = echarts.init(ref.current, undefined, { renderer: 'canvas' })
    const onResize = () => chart.current?.resize()
    window.addEventListener('resize', onResize)
    return () => { window.removeEventListener('resize', onResize); chart.current?.dispose() }
  }, [])

  useEffect(() => {
    const c = chart.current
    if (!c) return

    // 横轴：所有人 5m 点的时间戳并集（有序）
    const use5m = players.some(p => (p.series5m || []).length)
    const raw: string[] = []
    for (const p of players) {
      for (const s of (use5m ? (p.series5m || []) : p.series)) raw.push(s.ts)
    }
    const dates = Array.from(new Set(raw)).sort()
    const idx = new Map(dates.map((d, i) => [d, i]))

    const series: any[] = players.map((p, i) => {
      const src = (use5m ? (p.series5m || []) : p.series)
      const base = src[0]?.nav || p.series[0]?.nav || 1
      const data: (number | null)[] = new Array(dates.length).fill(null)
      let end = -1
      for (const s of src) {
        const j = idx.get(s.ts)
        if (j === undefined) continue
        data[j] = +((s.nav / base - 1) * 100).toFixed(2)
        if (j > end) end = j
      }
      // 只填到自己的最后一个点，之后保持 null（曲线在最后一笔成交处停住）
      let last: number | null = null
      for (let j = 0; j < data.length; j++) {
        if (j > end) { data[j] = null; continue }
        if (data[j] == null) data[j] = last
        else last = data[j]
      }
      return {
        name: p.username + (p.me ? '（你）' : ''),
        type: 'line', data, showSymbol: false, smooth: false, connectNulls: false,
        lineStyle: { width: p.me ? 2.2 : 1.4, color: COLORS[i % COLORS.length] },
        itemStyle: { color: COLORS[i % COLORS.length] },
        z: p.me ? 5 : 3,
      }
    })
    if (use5m && bench5m && bench5m.length) {
      const data: (number | null)[] = new Array(dates.length).fill(null)
      for (const b of bench5m) {
        const j = idx.get(b.ts)
        if (j !== undefined) data[j] = +((b.value - 1) * 100).toFixed(2)
      }
      series.push({
        name: '该股买入持有', type: 'line', data, showSymbol: false, connectNulls: false,
        lineStyle: { width: 1, color: '#5a6678', type: 'dashed' }, itemStyle: { color: '#5a6678' }, z: 1,
      })
    } else if (bench && bench.length && !use5m) {
      const data: (number | null)[] = new Array(dates.length).fill(null)
      for (const b of bench) {
        const j = idx.get(b.date)
        if (j !== undefined) data[j] = +((b.value - 1) * 100).toFixed(2)
      }
      let last: number | null = null
      for (let j = 0; j < data.length; j++) {
        if (data[j] == null) data[j] = last
        else last = data[j]
      }
      series.push({
        name: '该股买入持有', type: 'line', data, showSymbol: false,
        lineStyle: { width: 1, color: '#5a6678', type: 'dashed' }, itemStyle: { color: '#5a6678' }, z: 1,
      })
    }
    if (use5m && index5m && index5m.length) {
      const data: (number | null)[] = new Array(dates.length).fill(null)
      for (const b of index5m) {
        const j = idx.get(b.ts)
        if (j !== undefined) data[j] = +((b.value - 1) * 100).toFixed(2)
      }
      let last: number | null = null
      for (let j = 0; j < data.length; j++) {
        if (data[j] == null) data[j] = last
        else last = data[j]
      }
      series.push({
        name: '上证指数', type: 'line', data, showSymbol: false, connectNulls: false,
        lineStyle: { width: 1, color: '#e0a800', type: 'dashed' }, itemStyle: { color: '#e0a800' }, z: 2,
      })
    }

    const lab = (v: string) => (use5m ? v.slice(5, 16).replace(' ', ' ') : v.slice(5))
    c.setOption({
      backgroundColor: 'transparent',
      animation: false,
      grid: { left: 46, right: 12, top: 28, bottom: 40 },
      legend: { top: 0, itemWidth: 12, itemHeight: 2, textStyle: { color: '#9aa7ba', fontSize: 10 } },
      tooltip: {
        trigger: 'axis', confine: true,
        backgroundColor: 'rgba(18,23,34,0.96)', borderColor: '#2a3444', borderWidth: 1,
        textStyle: { color: '#d6dee9', fontSize: 11 },
        valueFormatter: (v: any) => (v == null ? '—' : (v >= 0 ? '+' : '') + Number(v).toFixed(2) + '%'),
      },
      xAxis: {
        type: 'category', data: dates.map(lab), boundaryGap: false,
        axisLine: { lineStyle: { color: '#2a3444' } },
        axisLabel: { color: '#7b8798', fontSize: 9, hideOverlap: true },
      },
      yAxis: {
        type: 'value', scale: true,
        splitLine: { lineStyle: { color: '#161d29' } },
        axisLabel: { color: '#7b8798', fontSize: 10, formatter: (v: number) => v.toFixed(2) + '%' },
      },
      dataZoom: use5m ? [
        { type: 'inside', start: 0, end: 100 },
        { type: 'slider', start: 0, end: 100, height: 14, bottom: 0,
          borderColor: '#1e2634', backgroundColor: '#0f1420',
          fillerColor: 'rgba(77,141,255,0.15)', handleStyle: { color: '#4d8dff' } },
      ] : undefined,
      series,
    }, true)
  }, [players, bench, bench5m, index5m])

  return <div ref={ref} style={{ height }} className="w-full" />
}
