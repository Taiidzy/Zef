// Type declarations for Vidstack custom elements used in JSX.
//
// `vidstack/player` only registers `media-player` and `media-provider`. There
// is no `<hls>`/`<video>` element: the provider element creates the media
// target itself, and sources are declared as `<source>` children (read by the
// provider's MutationObserver) and/or the `src` attribute of `<media-player>`.
import 'react'

type MediaElementProps = React.DetailedHTMLProps<
  React.HTMLAttributes<HTMLElement>,
  HTMLElement
>

declare module 'react' {
  namespace JSX {
    interface IntrinsicElements {
      'media-player': MediaElementProps & {
        src?: string
        playsinline?: string
        /** Prefer the browser's native HLS (Safari/iOS) over hls.js. */
        'prefer-native-hls'?: string
        crossorigin?: string
        poster?: string
        [key: string]: unknown
      }
      'media-provider': MediaElementProps & {
        [key: string]: unknown
      }
      'source': React.DetailedHTMLProps<
        React.SourceHTMLAttributes<HTMLSourceElement>,
        HTMLSourceElement
      >
    }
  }
}
