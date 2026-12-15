/**
 * Retick logo · 四烛谷形（左右红高、中间绿低）
 * viewBox 512 固定，size 由调用方给；dark = 深色底，light = 浅色底
 */
export function Logo({ size = 32, light = false, className = '' }: { size?: number; light?: boolean; className?: string }) {
  const RED = '#f0433a'
  const GREEN = '#10b981'
  const wick = (cx: number, wt: number, wb: number, c: string) => (
    <rect x={cx - 9} y={wt} width={18} height={wb - wt} rx={9} fill={c} />
  )
  const body = (cx: number, top: number, bh: number, c: string) => (
    <rect x={cx - 34 + 8.5} y={top + 8.5} width={51} height={bh - 17} rx={8} fill="none" stroke={c} strokeWidth={17} />
  )
  return (
    <svg width={size} height={size} viewBox="0 0 512 512" className={`shrink-0 ${className}`} aria-label="Retick">
      <rect width={512} height={512} rx={112} fill={light ? '#ffffff' : '#0b0e13'} />
      {wick(78, 118, 344, RED)}
      {body(78, 168, 126, RED)}
      {wick(196, 178, 400, GREEN)}
      {body(196, 226, 126, GREEN)}
      {wick(316, 228, 442, GREEN)}
      {body(316, 272, 118, GREEN)}
      {wick(436, 100, 328, RED)}
      {body(436, 152, 124, RED)}
    </svg>
  )
}

/** 品牌字标：logo + RETICK + 副标 */
export function Brand({ size = 34, subtitle = true, light = false }: { size?: number; subtitle?: boolean; light?: boolean }) {
  return (
    <div className="flex items-center gap-2.5 min-w-0">
      <Logo size={size} light={light} />
      <div className="min-w-0 leading-tight">
        <div className="text-base font-extrabold tracking-[0.06em] text-slate-100">RETICK</div>
        {subtitle && (
          <div className="text-[9px] tracking-[0.14em] text-muted/80 mt-0.5 whitespace-nowrap">5-MIN REPLAY · A-SHARE</div>
        )}
      </div>
    </div>
  )
}
