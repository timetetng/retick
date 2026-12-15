/**
 * 头像缩略图。有头像就显示图片，没有就回退成原来的「用户名首字 + 颜色」。
 */
export function Avatar({
  avatar, name, size = 20, color, className = '',
}: {
  avatar?: string | null
  name?: string | null
  size?: number
  color?: string
  className?: string
}) {
  const txt = (name || '?').slice(0, 1).toUpperCase()
  const style = { width: size, height: size, fontSize: Math.round(size * 0.55) }
  if (avatar) {
    return (
      <img
        src={avatar}
        alt={name || ''}
        style={style}
        className={`rounded-full object-cover border border-line shrink-0 ${className}`}
      />
    )
  }
  return (
    <span
      style={{ ...style, borderColor: color || '#2a3444', color: color || '#7b8798' }}
      className={`rounded-full border grid place-items-center leading-none shrink-0 ${className}`}
    >
      {txt}
    </span>
  )
}
