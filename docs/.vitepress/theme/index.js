import { defineAsyncComponent } from 'vue'
import DefaultTheme from 'vitepress/theme-without-fonts'
import '@fontsource-variable/geist'
import '@fontsource-variable/geist-mono'
import './style.css'
import Home from './components/Home.vue'

export default {
  extends: DefaultTheme,
  enhanceApp({ app }) {
    app.component('Home', Home)
    // Only some pages need these, so only they load them.
    app.component('MovedSections', defineAsyncComponent(() => import('./components/MovedSections.vue')))
    app.component('ReleaseList', defineAsyncComponent(() => import('./components/ReleaseList.vue')))
    app.component('TerminalScreen', defineAsyncComponent(() => import('./components/TerminalScreen.vue')))
  },
}
