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
