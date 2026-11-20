// Type declarations for Vidstack custom elements used in JSX.
import 'react'

declare module 'react' {
  namespace JSX {
    interface IntrinsicElements {
      'media-player': React.DetailedHTMLProps<
        React.HTMLAttributes<HTMLElement>,
        HTMLElement
      > & {
        src?: string
        playsinline?: string
        [key: string]: unknown
      }
      'hls': React.DetailedHTMLProps<
        React.HTMLAttributes<HTMLElement>,
        HTMLElement
      > & {
        src?: string
        [key: string]: unknown
      }
    }
  }
}
