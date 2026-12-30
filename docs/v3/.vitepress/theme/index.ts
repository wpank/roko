import DefaultTheme from 'vitepress/theme'
import type { Theme } from 'vitepress'
import { h, defineAsyncComponent } from 'vue'
import './custom.css'

// Async load heavy components (Three.js) to avoid SSR issues
const ParticleBackground = defineAsyncComponent(() =>
  import('../components/ParticleBackground.vue')
)
const SignalLifecycle3D = defineAsyncComponent(() =>
  import('../components/SignalLifecycle3D.vue')
)

// Sync load lightweight components
import CitationDatabase from '../components/CitationDatabase.vue'

// VitePress 1.6 prefetches the page each link in #app points at once the link scrolls into view,
// and reads that page from the link's `pathname`. An SVG <a>, which a Mermaid `click` line draws
// (explorer/crate-map's diagram and explorer/architecture's fallback), has no `pathname`, so the
// prefetch threw a TypeError (bug-ecc5da). VitePress 2 reads the URL from the link's href instead
// (getRoutableLinkUrl); until the site moves to it, an SVG link has the `pathname` an HTML link has.
if (typeof SVGAElement !== 'undefined' && !('pathname' in SVGAElement.prototype)) {
  Object.defineProperty(SVGAElement.prototype, 'pathname', {
    configurable: true,
    get(this: SVGAElement) {
      return new URL(this.href.animVal, this.baseURI).pathname
    },
  })
}

export default {
  extends: DefaultTheme,
  Layout() {
    return h(DefaultTheme.Layout, null, {
      'layout-bottom': () => h(ParticleBackground)
    })
  },
  enhanceApp({ app }) {
    app.component('ParticleBackground', ParticleBackground)
    app.component('SignalLifecycle3D', SignalLifecycle3D)
    app.component('CitationDatabase', CitationDatabase)
  },
} satisfies Theme
