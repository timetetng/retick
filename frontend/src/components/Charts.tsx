import { useEffect, useRef } from 'react'
import * as echarts from 'echarts'
import type { ChartBar, TradeMark } from '../lib/api'

const C = {
  up: '#ff4d4f',
  down: '#00c48c',
  axis: '#2a3444',
  label: '#7b8798',
  grid: '#161d29',
  ma5: '#f0b429',
  ma10: '#4d8dff',
  ma20: '#c86bfa',
  ma60: '#7b8798',
}

/**
 * 移动平均。
 *
 * data 里的 null 表示「还没走到的槽位」（5 分K 横轴固定 48 格，cutoff 之后留空），
 * 必须跳过：早期版本直接 Number(b.close) 把空槽当 0 参与计算，
 * 导致 MA 线末端被拉到 0 往下掉。
 */
function ma(data: (number | null)[], n: number): (number | null)[] {
  const out: (number | null)[] = []
  for (let i = 0; i < data.length; i++) {
    if (i < n - 1) { out.push(null); continue }
    let sum = 0
    let ok = true
    for (let k = i - n + 1; k <= i; k++) {
      const v = data[k]
      if (v == null) { ok = false; break }
      sum += v
    }
    out.push(ok ? +(sum / n).toFixed(3) : null)  // 内部精度，tooltip 再收成 2 位
  }
  return out
}

export interface TradeChartProps {
  period: 'day' | 'week' | 'm5' | 'm5d' | 'intraday' | 'intraday5'
  bars: ChartBar[]
  marks?: TradeMark[]
  cost?: number | null
  synthetic?: boolean
  resetKey?: string
  height?: number | string
  /** 分时图的换算基准（上一交易日收盘价），左轴价格用它换算才准 */
  basePrice?: number | null
  onHover?: (b: ChartBar | null) => void
}

/** 统一的行情图：日K/周K（含 MA、买卖点、成本线）、分时、近5日分时 */
export function TradeChart({ period, bars, marks = [], cost, synthetic, resetKey, height = 420, onHover, basePrice }: TradeChartProps) {
  const ref = useRef<HTMLDivElement>(null)
  const chart = useRef<echarts.ECharts | null>(null)
  // 用户手动拖过的缩放窗口：刷新数据时保留，不要回弹
  const zoomRef = useRef<{ start: number; end: number } | null>(null)


  useEffect(() => {
    if (!ref.current) return
    chart.current = echarts.init(ref.current, undefined, { renderer: 'canvas' })
    const c0 = chart.current
    // 记录用户拖动后的窗口
    c0.on('datazoom', () => {
      const op = c0.getOption() as any
      const dz = op?.dataZoom?.[0]
      if (dz && typeof dz.start === 'number') {
        zoomRef.current = { start: dz.start, end: dz.end }
      }
    })
    const onResize = () => c0.resize()
    window.addEventListener('resize', onResize)
    return () => { window.removeEventListener('resize', onResize); c0.dispose(); chart.current = null }
  }, [])

  // 切换周期/标的时重置缩放
  useEffect(() => { zoomRef.current = null }, [period, resetKey])

  useEffect(() => {
    const c = chart.current
    if (!c) return
    if (!bars.length) { c.clear(); return }

    const isK = period === 'day' || period === 'week' || period === 'm5' || period === 'm5d'
    const dates = bars.map(b => (period === 'm5' || period === 'm5d')
      ? (b.ts || '').slice(11, 16)
      : (isK ? (b.date || '').slice(2) : (b.ts || '').slice(11, 16)))
    // 空槽位保持 null，别当成 0
    const closes = bars.map(b => ((b as any).blank ? null : Number(b.close)))

    // ---- 买卖点：按 ts/date 对齐到 x 轴索引 ----
    const markPoints: any[] = []
    // 日内周期（m5/m5d/分时）必须用完整时间戳，用日期会把同一天的多笔
    // 买卖点全叠在同一根上（「看不到操作点」就是这个原因）
    const intradayLike = period === 'm5' || period === 'm5d' || period === 'intraday' || period === 'intraday5'
    const keyOf = (ts: string) => (intradayLike ? ts : ts.slice(0, 10))
    const idxOf = new Map<string, number>()
    bars.forEach((b, i) => idxOf.set(keyOf(b.ts || b.date || ''), i))
    // 先把点按 (x 索引, 方向, 玩家) 聚合成一组：同一根 K 线上同一人的多笔
    // 只画一个标签（带笔数），否则几十个胶囊叠一起完全看不清。
    type G = { i: number; side: string; label: string; color?: string; avatar?: string; price: number; qty: number; n: number; names: string[] }
    const groups = new Map<string, G>()
    for (const m of marks) {
      let i = idxOf.get(keyOf(m.ts))
      if (i === undefined && period === 'week') {
        // 周K：找覆盖该日的周（第一根日期 <= m.ts 的最后一根）
        let k = -1
        bars.forEach((b, j) => { if ((b.date || '') <= m.ts.slice(0, 10)) k = j })
        i = k >= 0 ? k : undefined
      }
      if (i === undefined) continue
      // 多人局：每个玩家有自己的颜色和首字前缀，避免「混在一起看不清」
      const own = (m as any).owner_color as string | undefined
      const pre = ((m as any).owner_label as string | undefined) || ''
      const av = ((m as any).owner_avatar as string | undefined) || ''
      // 有头像的玩家按头像分组，没有的按首字前缀分组
      const key = av ? `${i}|${m.side}|av:${av.slice(-24)}` : `${i}|${m.side}|${pre}`
      const g = groups.get(key)
      if (g) {
        g.qty += Number(m.qty) || 0
        g.n += 1
        if (!g.names.includes(m.name)) g.names.push(m.name)
      } else {
        groups.set(key, { i, side: m.side, label: pre, color: own, avatar: av, price: Number(m.eff_price) || 0, qty: Number(m.qty) || 0, n: 1, names: [m.name] })
      }
    }

    // 同一 x 索引上有多个标签（多个玩家 / 买卖同时）时错开位置，避免糊成一团
    const perIdx = new Map<number, number>()
    const sortedGroups = [...groups.values()].sort((a, b) => a.i - b.i || (a.side === 'buy' ? -1 : 1))
    for (const g of sortedGroups) {
      const slot = perIdx.get(g.i) || 0
      perIdx.set(g.i, slot + 1)
      const isBuy = g.side === 'buy'
      // 同一根 K 上可能同时挂着多个玩家/多笔，标签必须横向扇形错开，
      // 否则几十个胶囊在同一坐标上叠成一团（「根本看不清」）。
      const ring = Math.floor(slot / 2)
      const dx = (slot % 2 === 0 ? -1 : 1) * (isBuy ? -1 : 1) * Math.min(ring + 1, 4) * 11
      markPoints.push({
        name: isBuy ? 'B' : 'S',
        coord: [g.i, g.price],
        symbol: 'circle',
        symbolSize: 5,
        itemStyle: { color: g.color || (isBuy ? C.up : C.down), borderColor: '#fff', borderWidth: 1 },
        label: {
          show: true,
          // 有头像时用富文本把头像画在标签前面，否则沿用原来的首字前缀
          formatter: g.avatar
            ? `{av|}${isBuy ? 'B' : 'S'}${g.n > 1 ? g.n : ''}`
            : `${g.label}${isBuy ? 'B' : 'S'}${g.n > 1 ? g.n : ''}`,
          rich: g.avatar
            ? { av: { width: 9, height: 9, align: 'center', backgroundColor: { image: g.avatar }, borderRadius: 5 } }
            : undefined,
          position: isBuy ? 'bottom' : 'top',
          offset: [dx, 0],
          distance: 4 + Math.min(ring, 3) * 6,
          color: '#fff',
          fontSize: 8,
          fontWeight: 'bold' as const,
          lineHeight: 11,
          backgroundColor: g.color || (isBuy ? '#c2362f' : '#1f8a62'),
          padding: [1, 3],
          borderRadius: 6,
        },
        labelLine: { show: false },
        tooltip: {
          formatter: () =>
            `${isBuy ? '买入' : '卖出'} ${g.names.join(', ')}<br/>` +
            (g.n > 1
              ? `${g.n} 笔 · 共 ${g.qty} 股 · 均价 ${g.price.toFixed(2)}`
              : `成交均价 ${g.price.toFixed(2)} · ${g.qty} 股`),
        },
      })
    }

    // 主图固定两根 y 轴（右=价格/百分比，左=价格），成交量轴在其后
    const VOL_Y = 2
    const series: any[] = []
    const gridMain = { left: 62, right: 58, top: 26, height: isK ? '58%' : '58%' }

    if (isK) {
      series.push({
        name: 'K线', type: 'candlestick',
        // blank = 还没走到的槽位，用 '-' 占位：X 轴长度固定，不随 tick 伸缩
        data: bars.map(b => (b as any).blank ? '-' : [b.open, b.close, b.low, b.high]),
        itemStyle: { color: C.up, color0: C.down, borderColor: C.up, borderColor0: C.down },
        barMaxWidth: (period === 'm5' || period === 'm5d') ? 6 : undefined,
        markPoint: { data: markPoints, animation: false },
        markLine: (cost || basePrice) ? {
          symbol: 'none', silent: true,
          // 每个 data 项自带 label，系列级不能再写 formatter（cost 为 null 时会炸）
          label: { show: false },
          data: [
            ...(basePrice && basePrice > 0 ? [{
              yAxis: basePrice,
              lineStyle: { color: '#5a6678', type: 'solid', width: 1, opacity: 0.7 },
              label: {
                show: true, formatter: `昨收 ${Number(basePrice).toFixed(2)}`,
                color: '#8a97a8', fontSize: 9, position: 'insideStartTop',
              },
            }] : []),
            ...(cost ? [{
              yAxis: cost,
              lineStyle: { color: '#ff9f43', type: 'dashed', width: 1.2, opacity: 0.95 },
              label: {
                show: true, formatter: `成本 ${cost.toFixed(2)}`,
                color: '#ff9f43', fontSize: 10, position: 'insideEndTop',
                backgroundColor: 'rgba(255,159,67,0.12)', padding: [1, 3], borderRadius: 2,
              },
            }] : []),
          ],
        } : undefined,
      })
      const mas: [number, string][] = [[5, C.ma5], [10, C.ma10], [20, C.ma20], [60, C.ma60]]
      for (const [n, color] of mas) {
        series.push({
          name: `MA${n}`, type: 'line', data: ma(closes, n), smooth: true,
          showSymbol: false, lineStyle: { width: 1, color }, itemStyle: { color },
          connectNulls: false,
        })
      }
      series.push({
        name: '成交量', type: 'bar', xAxisIndex: 1, yAxisIndex: VOL_Y,
        data: bars.map(b => ({
          value: (b as any).blank ? null : (b.volume ?? 0),
          itemStyle: { color: (b.close ?? 0) >= (b.open ?? 0) ? C.up : C.down, opacity: 0.65 },
        })),
        barWidth: '55%',
      })
    } else {
      // 分时：以百分比（相对昨收）绘图；近5日按日分段并加分隔线
      // blank（还没走到的槽位）= null，曲线只画到当前 tick，右侧留白
      const pcts = bars.map(b => ((b as any).blank ? null : Number(b.pct ?? 0)))
      const seg = period === 'intraday5'
      // 当日均价线：累计成交额/累计成交量
      let cumAmt = 0, cumVol = 0
      const avgLine: (number | null)[] = []
      const firstClose = Number(bars[0]?.close ?? 0)
      const firstPct = Number(pcts[0] ?? 0)
      const basePrice = firstPct !== 0 ? firstClose / (1 + firstPct / 100) : firstClose
      for (const b of bars) {
        if ((b as any).blank) { avgLine.push(null); continue }
        cumAmt += Number(b.amount ?? 0)
        cumVol += Number(b.volume ?? 0)
        const avg = cumVol > 0 ? cumAmt / cumVol : null
        if (avg && basePrice > 0) avgLine.push(+((avg / basePrice - 1) * 100).toFixed(3))
        else avgLine.push(pcts[avgLine.length] ?? null)
      }
      series.push({
        name: '均价', type: 'line', data: avgLine, showSymbol: false, smooth: false,
        lineStyle: { width: 1.2, color: '#f0b429' }, itemStyle: { color: '#f0b429' },
      })
      series.push({
        name: '分时', type: 'line', data: pcts, showSymbol: false, smooth: false,
        lineStyle: { width: 1.4, color: '#5aa9ff' },
        itemStyle: { color: '#5aa9ff' },
        areaStyle: {
          color: new echarts.graphic.LinearGradient(0, 0, 0, 1, [
            { offset: 0, color: 'rgba(90,169,255,0.28)' },
            { offset: 1, color: 'rgba(90,169,255,0.02)' },
          ]),
        },
        markLine: {
          symbol: 'none', silent: true,
          label: { show: false },
          data: [
            { yAxis: 0, lineStyle: { color: '#5a6678', type: 'solid', width: 1 } },
            ...(cost ? [{ yAxis: cost, lineStyle: { color: C.ma5, type: 'dashed', width: 1 },
                          label: { show: true, formatter: `成本 ${cost.toFixed(2)}`, color: C.ma5, fontSize: 10 } }] : []),
          ],
        },
      })
      if (seg) {
        const lines: any[] = []
        bars.forEach((b, i) => {
          if (i > 0 && bars[i - 1].date !== b.date) {
            lines.push({ xAxis: i - 0.5, lineStyle: { color: '#2f3a4d', type: 'dashed', width: 1 } })
          }
        })
        // 每日分隔线挂在 x 轴上，用 markLine 的 xAxis 形式
        const main = series.find((x: any) => x.name === '分时')
        if (main) main.markLine = {
          symbol: 'none', silent: true, label: { show: false },
          data: [
            { yAxis: 0, lineStyle: { color: '#5a6678', width: 1 } },
            ...lines,
          ],
        }
        // 日期标注
        const dayStarts: { i: number; d: string }[] = []
        bars.forEach((b, i) => {
          if (i === 0 || bars[i - 1].date !== b.date) dayStarts.push({ i, d: (b.date || '').slice(5) })
        })
        if (main) main.markPoint = {
          symbol: 'none', silent: true,
          data: dayStarts.map(s => ({
            coord: [s.i, Math.max(...(pcts.filter(v => v != null) as number[]))],
            value: s.d,
            label: { show: true, color: C.label, fontSize: 10, position: 'insideTop', distance: 2 },
          })),
        }
      }
      series.push({
        name: '成交量', type: 'bar', xAxisIndex: 1, yAxisIndex: VOL_Y,
        data: bars.map((b, i) => ({
          value: (b as any).blank ? null : (b.volume ?? 0),
          itemStyle: { color: Number(pcts[i] ?? 0) >= 0 ? C.up : C.down, opacity: 0.5 },
        })),
        barWidth: '55%',
      })
      // 分时也画买卖点
      if (marks.length) {
        const pts: any[] = []
        for (const m of marks) {
          const i = idxOf.get(keyOf(m.ts))
          if (i === undefined || pcts[i] == null) continue
          const isBuy = m.side === 'buy'
          const own = (m as any).owner_color as string | undefined
          const pre = ((m as any).owner_label as string | undefined) || ''
          pts.push({
            coord: [i, pcts[i]],
            symbol: 'circle', symbolSize: 7,
            itemStyle: { color: own || (isBuy ? C.up : C.down), borderColor: '#fff', borderWidth: 1 },
            label: {
              show: true, formatter: pre + (isBuy ? 'B' : 'S'),
              position: isBuy ? 'bottom' : 'top', distance: 3, color: '#fff',
              fontSize: 9, fontWeight: 'bold' as const, lineHeight: 12,
              backgroundColor: own || (isBuy ? '#c2362f' : '#1f8a62'),
              padding: [1, 4], borderRadius: 7,
            },
          })
        }
        const main2 = series.find((x: any) => x.name === '分时')
        if (main2) main2.markPoint = {
          ...(main2.markPoint || {}),
          data: [...((main2.markPoint?.data) || []), ...pts],
        }
      }
    }

    const xAxis: any[] = [
      {
        type: 'category', gridIndex: 0, data: dates, boundaryGap: isK,
        axisLine: { lineStyle: { color: C.axis } },
        axisLabel: {
          color: C.label, fontSize: 10,
          formatter: (v: string) => v,
          hideOverlap: true,
        },
        splitLine: { show: false },
      },
    ]
    // 左轴价格、右轴价格/百分比，两轴必须共用同一刻度（min/max + splitNumber 完全一致）
    const splitNumber = 6
    const yAxis: any[] = []
    if (isK) {
      // K 线：用本段数据的真实价格范围，两轴同范围，刻度天然对齐
      let lo = Infinity, hi = -Infinity
      for (const b of bars) {
        if ((b as any).blank) continue
        for (const v of [b.low, b.high]) {
          const n = Number(v)
          if (Number.isFinite(n) && n > 0) { if (n < lo) lo = n; if (n > hi) hi = n }
        }
      }
      // 成本线、昨收（真实价）都要在可视范围内，否则会被显式 min/max 裁到图外，
      // 看起来就像「真实价格不在 K 线上」
      for (const extra of [cost ?? 0, basePrice ?? 0]) {
        const e = Number(extra)
        if (Number.isFinite(e) && e > 0) {
          if (e < lo) lo = e
          if (e > hi) hi = e
        }
      }
      if (!Number.isFinite(lo) || !Number.isFinite(hi) || hi <= lo) {
        const cs = bars.filter(b => !(b as any).blank).map(b => Number(b.close) || 1)
        lo = Math.min(...cs) * 0.98
        hi = Math.max(...cs) * 1.02
      }
      const padK = (hi - lo) * 0.06 || 0.1
      const minK = +(lo - padK).toFixed(2)
      const maxK = +(hi + padK).toFixed(2)
      yAxis.push({
        type: 'value', gridIndex: 0, position: 'right', scale: false,
        min: minK, max: maxK, splitNumber,
        splitLine: { lineStyle: { color: C.grid } },
        axisLabel: { color: C.label, fontSize: 10, formatter: (v: number) => v.toFixed(2) },
      })
      yAxis.push({
        type: 'value', gridIndex: 0, position: 'left', scale: false,
        min: minK, max: maxK, splitNumber,
        splitLine: { show: false }, axisLine: { show: false }, axisTick: { show: false },
        axisLabel: { color: C.label, fontSize: 10, formatter: (v: number) => v.toFixed(2) },
      })
    } else {
      // 分时：右轴百分比、左轴价格，基准必须是「上一交易日收盘价」
      const pctsAll = bars.filter(b => !(b as any).blank).map(b => Number(b.pct ?? 0))
      const pc0 = (basePrice && basePrice > 0)
        ? Number(basePrice)
        : (() => {
            // 兜底：用第一根反推（仅当日分时准确，近5日会偏）
            const b0 = bars[0]
            if (!b0) return 0
            const p0 = Number(b0.pct ?? 0)
            const c0 = Number(b0.close ?? 0)
            return p0 !== 0 ? c0 / (1 + p0 / 100) : c0
          })()
      // 让价格轴在 0% 处正好等于昨收：min/max 以 0% 为锚对称留白
      const span = Math.max(Math.abs(Math.min(0, ...pctsAll)), Math.abs(Math.max(0, ...pctsAll)))
      const pad = Math.max(0.2, span * 0.15)
      const minP = +(-Math.max(span + pad, 0.5)).toFixed(2)
      const maxP = +Math.max(span + pad, 0.5).toFixed(2)
      yAxis.push({
        type: 'value', gridIndex: 0, position: 'right', scale: false,
        min: minP, max: maxP, splitNumber,
        splitLine: { lineStyle: { color: C.grid } },
        axisLabel: { color: C.label, fontSize: 10, formatter: (v: number) => `${v.toFixed(2)}%` },
      })
      yAxis.push({
        type: 'value', gridIndex: 0, position: 'left', scale: false,
        min: minP, max: maxP, splitNumber,
        splitLine: { show: false }, axisLine: { show: false }, axisTick: { show: false },
        axisLabel: {
          color: C.label, fontSize: 10,
          formatter: (v: number) => (pc0 > 0 ? (pc0 * (1 + v / 100)).toFixed(2) : '—'),
        },
      })
    }
    xAxis.push({
      type: 'category', gridIndex: 1, data: dates, boundaryGap: true,
      axisLabel: { show: false }, axisLine: { lineStyle: { color: C.axis } },
    })
    yAxis.push({ gridIndex: 1, scale: true, splitLine: { show: false }, axisLabel: { show: false } })

    // 调试钩子：把实际喂给 echarts 的轴范围与数据首尾暴露出来，便于排查错位
    ;(window as any).__qgInst = c
    ;(window as any).__qgChart = {
      period, n: bars.length, cost: cost ?? null,
      yMin: isK ? (yAxis[0] as any).min : (yAxis[0] as any).min,
      yMax: isK ? (yAxis[0] as any).max : (yAxis[0] as any).max,
      first: bars[0], last: bars[bars.length - 1],
      lows: bars.map(b => Number(b.low)), highs: bars.map(b => Number(b.high)),
    }

    try {
    c.setOption({
      backgroundColor: 'transparent',
      animation: false,
      textStyle: { fontFamily: 'inherit' },
      grid: [gridMain, { left: 62, right: 58, top: '76%', height: '16%' }],
      legend: {
        show: true, top: 0, left: 8, itemWidth: 12, itemHeight: 2,
        textStyle: { color: '#9aa7ba', fontSize: 10 },
        data: isK ? ['MA5', 'MA10', 'MA20', 'MA60'] : ['分时', '均价'],
      },
      tooltip: {
        trigger: 'axis',
        // confine：提示框必须留在画布内，否则贴顶时会被裁掉一半
        confine: true,
        enterable: false,
        axisPointer: {
          type: 'cross',
          label: { backgroundColor: '#2a3444', fontSize: 10, precision: 2 },
        },
        backgroundColor: 'rgba(18,23,34,0.96)',
        borderColor: '#2a3444',
        borderWidth: 1,
        padding: [6, 8],
        textStyle: { color: '#d6dee9', fontSize: 11 },
        extraCssText: 'border-radius:6px;box-shadow:0 4px 16px rgba(0,0,0,.55);',
        formatter: (ps: any) => {
          const arr = Array.isArray(ps) ? ps : [ps]
          if (!arr.length) return ''
          const i = arr[0].dataIndex as number
          const b = bars[i]
          if (!b || (b as any).blank) return ''
          const f2 = (v: any) => (v == null || v === '' ? '—' : Number(v).toFixed(2))
          const head = isK ? (b.date || '') : (b.ts || '').slice(5, 16)
          const pctv = b.pct != null ? Number(b.pct)
            : (i > 0 && bars[i - 1].close ? (Number(b.close) / Number(bars[i - 1].close) - 1) * 100 : null)
          const tone = pctv == null ? '#d6dee9' : pctv >= 0 ? C.up : C.down
          const row = (k: string, v: string, color = '#d6dee9') =>
            `<tr><td style="color:${C.label};padding-right:12px;white-space:nowrap">${k}</td>`
            + `<td style="color:${color};text-align:right;white-space:nowrap;font-variant-numeric:tabular-nums">${v}</td></tr>`
          const vol = b.volume != null
            ? (Number(b.volume) >= 1e8 ? (Number(b.volume) / 1e8).toFixed(2) + '亿'
               : (Number(b.volume) / 1e4).toFixed(2) + '万')
            : '—'
          const amt = b.amount != null
            ? (Number(b.amount) >= 1e8 ? (Number(b.amount) / 1e8).toFixed(2) + '亿'
               : (Number(b.amount) / 1e4).toFixed(0) + '万')
            : '—'
          return `<div style="font-size:11px;line-height:1.45">`
            + `<div style="color:${C.label};margin-bottom:3px">${head}</div>`
            + `<table style="border-collapse:collapse">`
            + row('开', f2(b.open)) + row('高', f2(b.high)) + row('低', f2(b.low))
            + row('收', f2(b.close), tone)
            + (pctv == null ? '' : row('涨跌', (pctv >= 0 ? '+' : '') + pctv.toFixed(2) + '%', tone))
            + (isK ? row('量', vol) + row('额', amt) : row('额', amt))
            + `</table></div>`
        },
      },
      axisPointer: { link: [{ xAxisIndex: 'all' }] },
      xAxis,
      yAxis,
      dataZoom: (() => {
        const z = zoomRef.current
        const start = z ? z.start : 0
        const end = z ? z.end : 100
        return [
          { type: 'inside', xAxisIndex: [0, 1], start, end, minValueSpan: 3 },
          { type: 'slider', xAxisIndex: [0, 1], bottom: 0, height: 12, start, end,
            borderColor: C.grid, fillerColor: 'rgba(77,141,255,0.15)',
            textStyle: { color: C.label, fontSize: 9 } },
        ]
      })(),
      graphic: synthetic
        ? [{
            type: 'text', right: 10, top: 4,
            style: { text: '合成（成分股等权）', fill: C.label, fontSize: 10 },
          }]
        : [],
      series,
    }, true)
    } catch (e) {
      console.error('[chart] setOption failed', period, e)
    }

    c.off('showTip')
    if (onHover) {
      c.on('updateAxisPointer', (e: any) => {
        const i = e?.axesInfo?.[0]?.value
        onHover(typeof i === 'number' ? bars[i] : null)
      })
    }
  }, [period, bars, marks, cost, synthetic])

  return <div ref={ref} style={{ width: '100%', height }} />
}

/** 报告页净值曲线 */
export function NavChart({ nav, bench, height = 300 }: {
  nav: { ts: string; nav: number }[]
  bench?: { hs300?: { date: string; value: number }[]; equal?: { date: string; value: number }[] }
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
    if (!chart.current) return
    const dates = nav.map(n => n.ts.slice(0, 10))
    const base = nav[0]?.nav || 1
    const self = nav.map(n => +((n.nav / base - 1) * 100).toFixed(2))
    const series: any[] = [{
      name: '本局', type: 'line', data: self, showSymbol: false, smooth: true,
      lineStyle: { width: 2, color: '#4d8dff' }, itemStyle: { color: '#4d8dff' },
    }]
    const hs = bench?.hs300 || []
    if (hs.length) {
      const b0 = hs[0].value
      const m = new Map(hs.map(h => [h.date, +((h.value / b0 - 1) * 100).toFixed(2)]))
      series.push({
        name: '沪深300', type: 'line', data: dates.map(d => m.get(d) ?? null),
        showSymbol: false, smooth: true, lineStyle: { width: 1.4, color: '#ffb020' }, itemStyle: { color: '#ffb020' },
      })
    }
    const eq = bench?.equal || []
    if (eq.length) {
      const b0 = eq[0].value
      const m = new Map(eq.map(h => [h.date, +((h.value / b0 - 1) * 100).toFixed(2)]))
      series.push({
        name: '全股等权', type: 'line', data: dates.map(d => m.get(d) ?? null),
        showSymbol: false, smooth: true, lineStyle: { width: 1.4, color: '#9b7bff' }, itemStyle: { color: '#9b7bff' },
      })
    }
    chart.current.setOption({
      backgroundColor: 'transparent', animation: false,
      legend: { textStyle: { color: '#9aa7ba' }, top: 0 },
      grid: { left: 52, right: 16, top: 34, bottom: 28 },
      tooltip: { trigger: 'axis' },
      xAxis: { type: 'category', data: dates, axisLabel: { color: C.label, fontSize: 10 }, axisLine: { lineStyle: { color: C.axis } } },
      yAxis: { type: 'value', axisLabel: { color: C.label, fontSize: 10, formatter: '{value}%' }, splitLine: { lineStyle: { color: C.grid } } },
      series,
    }, true)
  }, [nav, bench])

  return <div ref={ref} style={{ width: '100%', height }} />
}
