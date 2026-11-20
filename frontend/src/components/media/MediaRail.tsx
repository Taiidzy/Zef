import type { ReactNode } from 'react'
import { Link } from 'react-router-dom'
import { FiChevronRight } from 'react-icons/fi'

export function SectionHeader({
  title,
  linkTo,
  count,
}: {
  title: string
  linkTo?: string
  count?: number
}) {
  return (
    <div className="section-heading">
      <div className="flex items-center gap-3">
        <h2>{title}</h2>
        {typeof count === 'number' && (
          <span className="text-xs font-medium text-ink-500">{count}</span>
        )}
      </div>
      {linkTo && (
        <Link
          to={linkTo}
          className="flex items-center gap-0.5 text-xs font-medium text-ink-400 hover:text-white transition-colors"
        >
          Все
          <FiChevronRight size={15} />
        </Link>
      )}
    </div>
  )
}

export function MediaRail({
  title,
  linkTo,
  count,
  children,
}: {
  title: string
  linkTo?: string
  count?: number
  children: ReactNode
}) {
  return (
    <section className="mt-8">
      <SectionHeader title={title} linkTo={linkTo} count={count} />
      <div className="media-rail">{children}</div>
    </section>
  )
}

export function MediaGridSection({
  title,
  linkTo,
  count,
  children,
}: {
  title: string
  linkTo?: string
  count?: number
  children: ReactNode
}) {
  return (
    <section className="mt-8">
      <SectionHeader title={title} linkTo={linkTo} count={count} />
      <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-4 sm:gap-5">
        {children}
      </div>
    </section>
  )
}
