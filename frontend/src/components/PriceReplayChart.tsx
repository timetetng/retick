import { useEffect, useRef } from 'react'
import * as echarts from 'echarts'
import type { TradeMark } from '../lib/api'

interface Point { ts: string; close: number }

interface Props {
  bars: Point[]
  marks?: TradeMark[]
  height?: number | string
  color?: string
}

/**
 * 结算回放用的价格曲线：5 分钟收盘价折线（不是日线，避免「按天看不出区别」）。
 * 买卖点直接落在那一根 5 分钟的收盘价上，标签带成交价，缩放后能看清价位。
 */
export function PriceReplayChart({ bars, marks = [], height = 320, color = '#4d8dff' }: Props) {
  const ref = useRef<HTMLDivElement>(null)
  const chart = useRef<echarts.ECharts | null>(null)
  const key = bars.length + '|' + (bars[0]?.ts || '') + '|' + (bars[bars.length - 1]?.ts || '') +
    '|' + marks.map(m => m.ts + m.side + m.price).join(',')

  useEffect(() => {
    if (!ref.current) return
    if (!chart.current) chart.current = echarts.init(ref.current, undefined, { renderer: 'canvas' })
    const c = chart.current
    if (!bars.length) { c.clear(); return }

    const tsList = bars.map(b => b.ts)
    const closes = bars.map(b => b.close)
    const idxOf = new Map<string, number>()
    tsList.forEach((t, i) => idxOf.set(t, i))
    // 成交时间可能落在两个 5m 之间？不会——撮合按 tick 成交，ts 必有对应 K 线；
    // 但保险起见找不到就取「不晚于它的最后一根」。
    const nearest = (ts: string) => {
      const exact = idxOf.get(ts)
      if (exact !== undefined) return exact
      let lo = 0, hi = tsList.length - 1, best = -1
      while (lo <= hi) {
        const mid = (lo + hi) >> 1
        if (tsList[mid] <= ts) { best = mid; lo = mid + 1 } else hi = mid - 1
      }
      return best >= 0 ? best : undefined
    }

    // 同一根 K 上同方向多笔合并成一个标签（带笔数 + 成交均价）
    type G = { i: number; side: string; n: number; amt: number; qty: number }
    const gmap = new Map<string, G>()
    for (const m of marks) {
      const i = nearest(m.ts || '')
      if (i === undefined) continue
      const k = i + '|' + m.side
      const g = gmap.get(k) || { i, side: m.side, n: 0, amt: 0, qty: 0 }
      g.n += 1
      g.amt += (Number(m.eff_price) || Number(m.price) || 0) * (Number(m.qty) || 0)
      g.qty += Number(m.qty) || 0
      gmap.set(k, g)
    }
    const pts: any[] = []
    for (const g of gmap.values()) {
      const isBuy = g.side === 'buy'
      const avg = g.qty > 0 ? g.amt / g.qty : closes[g.i]
      pts.push({
        name: isBuy ? 'B' : 'S',
        // 点画在实际成交价上：这才是「买入/卖出在什么价位」
        coord: [tsList[g.i], avg],
        symbol: 'circle',
        symbolSize: 5,
        itemStyle: { color: isBuy ? '#e8544a' : '#1f9e6f', borderColor: '#fff', borderWidth: 1.2 },
        label: {
          show: true,
          formatter: isBuy ? `B ${avg.toFixed(2)}` : `S ${avg.toFixed(2)}`,
          position: isBuy ? 'top' : 'bottom',
          distance: 3,
          color: '#fff',
          fontSize: 8,
          fontWeight: 'bold',
          lineHeight: 10,
          backgroundColor: isBuy ? 'rgba(200,64,56,0.9)' : 'rgba(28,124,92,0.9)',
          padding: [1, 3],
          borderRadius: 3,
        },
        labelLine: { show: false },
        tooltip: {
          formatter: () => `${isBuy ? '买入' : '卖出'} ${g.n} 笔<br/>均价 ${avg.toFixed(2)} · 共 ${g.qty} 股`,
        },
      })
    }

    const lo = Math.min(...closes)
    const hi = Math.max(...closes)
    const pad = (hi - lo) * 0.06 || 0.2
    const lab = (v: string) => v.slice(11, 16)

    try {
      c.setOption({
        animation: false,
        grid: { left: 8, right: 52, top: 20, bottom: 30, containLabel: true },
        tooltip: {
          trigger: 'axis', confine: true,
          backgroundColor: 'rgba(18,23,34,0.96)', borderColor: '#2a3444', borderWidth: 1,
          textStyle: { color: '#d6dee9', fontSize: 11 },
          formatter: (ps: any) => {
            const p = Array.isArray(ps) ? ps[0] : ps
            if (!p) return ''
            const b = bars[p.dataIndex]
            return `<div style="color:#8a97a8;font-size:10px">${b.ts.slice(0, 16)}</div>` +
              `<div style="margin-top:2px">${Number(p.value).toFixed(2)}</div>`
          },
        },
        xAxis: {
          type: 'category', data: tsList, boundaryGap: false,
          axisLine: { lineStyle: { color: '#2a3444' } },
          axisLabel: { color: '#7b8798', fontSize: 9, interval: 'auto', formatter: lab },
          axisTick: { show: false },
        },
        yAxis: {
          type: 'value', position: 'right', scale: true,
          min: +(lo - pad).toFixed(2), max: +(hi + pad).toFixed(2),
          splitLine: { lineStyle: { color: '#161d29' } },
          axisLabel: { color: '#7b8798', fontSize: 9, formatter: (v: number) => v.toFixed(2) },
        },
        dataZoom: [
          { type: 'inside', start: 0, end: 100 },
          { type: 'slider', start: 0, end: 100, height: 14, bottom: 0,
            borderColor: '#1e2634', backgroundColor: '#0f1420',
            fillerColor: 'rgba(77,141,255,0.15)', handleStyle: { color: '#4d8dff' },
            labelFormatter: (v: number) => (tsList[Math.round(v)] || '').slice(5, 16) },
        ],
        series: [{
          type: 'line',
          data: closes,
          showSymbol: false,
          smooth: 0.1,
          lineStyle: { width: 1.3, color },
          itemStyle: { color },
          areaStyle: {
            color: new echarts.graphic.LinearGradient(0, 0, 0, 1, [
              { offset: 0, color: 'rgba(77,141,255,0.18)' },
              { offset: 1, color: 'rgba(77,141,255,0.01)' },
            ]),
          },
          markPoint: { data: pts, animation: false },
        }],
      }, true)
    } catch (e) {
      console.error('[replay chart] setOption failed', e)
    }
  }, [key])

  useEffect(() => {
    if (!ref.current) return
    const ro = new ResizeObserver(() => chart.current?.resize())
    ro.observe(ref.current)
    return () => { ro.disconnect(); chart.current?.dispose(); chart.current = null }
  }, [])

  return <div ref={ref} style={{ width: '100%', height: typeof height === 'number' ? `${height}px` : height }} />
}
