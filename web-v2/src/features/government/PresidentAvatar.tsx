// A president's face: the licensed portrait in greyscale, or their initials. One treatment everywhere, no party colour.
import { portraitSrc, type Portrait } from '@/api/civic'
import { Avatar, AvatarFallback, AvatarImage } from '@/components/ui/avatar'
import { cn } from '@/lib/utils'

export type AvatarSize = 20 | 28 | 40 | 56 | 96
export type AvatarPerson = { person_key: string; name: string; initials: string; portrait: Portrait | null }
export type PresidentAvatarProps = {
  person: AvatarPerson
  size: AvatarSize
  /** true (default) when the name is written next to the face, so the image is `alt=""`; false uses the portrait's own alt text */
  decorative?: boolean
  className?: string
}

export function PresidentAvatar({ person, size, decorative = true, className }: PresidentAvatarProps) {
  const { portrait } = person
  const big = size === 96
  const src = portraitSrc(portrait, big ? 256 : 96)
  const retina = !big && portrait ? portraitSrc(portrait, 256) : null
  return (
    <Avatar
      className={cn('rounded-full bg-bg3 ring-1 ring-line2', className)}
      style={{ width: size, height: size }}
      data-person={person.person_key}
      {...(decorative ? { 'aria-hidden': true } : {})}
    >
      {src && (
        <AvatarImage
          src={src}
          srcSet={retina ? `${src} 1x, ${retina} 2x` : undefined}
          alt={decorative ? '' : (portrait?.alt ?? person.name)}
          width={size}
          height={size}
          loading="lazy"
          decoding="async"
          className="rounded-full object-cover grayscale contrast-[1.05]"
        />
      )}
      <AvatarFallback className="bg-bg3 font-semibold text-ink2" style={{ fontSize: Math.round(size * 0.4) }}>
        {person.initials}
      </AvatarFallback>
    </Avatar>
  )
}
