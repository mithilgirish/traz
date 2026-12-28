<script setup>
import { computed, onMounted, ref } from 'vue'
import { data as installs } from '../installs.data.mjs'
import { data as releases } from '../releases.data.mjs'
import SegmentedTabs from './SegmentedTabs.vue'

const latest = releases[0]
const selected = ref(installs[0].id)
const current = computed(() => installs.find((i) => i.id === selected.value))
// The hero has room for the name of the script, not for its whole address.
const short = computed(() => current.value.command.replace(/^(curl|irm) .*\/([\w.-]+)/, '$1 …/$2'))

onMounted(() => {
  // Show the command for the visitor's own system first.
  const platform = navigator.userAgentData?.platform || navigator.platform || ''
  if (/win/i.test(platform)) selected.value = 'windows'
})

const screens = [
  { id: 'timeline', label: 'Timeline', text: 'Everything that happened, by day, with who did it and on which branch.' },
  { id: 'agents', label: 'Agents', text: 'What your coding agents are doing right now, and which one waits for you.' },
  { id: 'notes', label: 'Notes', text: 'Ideas and to-dos that you and your agents share.' },
  { id: 'cuby', label: 'Cuby', text: 'A book for every decision, a firefly for every fixed bug.' },
]
const shown = ref('timeline')

const copied = ref('')
async function copy(text, key) {
  try {
    await navigator.clipboard.writeText(text)
    copied.value = key
    setTimeout(() => {
      if (copied.value === key) copied.value = ''
    }, 1800)
  } catch {
    copied.value = ''
  }
}

const tools = [
  { name: 'Claude Code', link: '/AGENT_INTEGRATION#claude-code' },
  { name: 'Codex', link: '/AGENT_INTEGRATION#openai-codex-cli' },
  { name: 'Grok Build (formerly Cursor)', link: '/AGENT_INTEGRATION#grok-build-formerly-cursor' },
  { name: 'Antigravity', link: '/AGENT_INTEGRATION#antigravity' },
  { name: 'OpenCode', link: '/AGENT_INTEGRATION#opencode' },
  { name: 'GitHub Copilot', link: '/AGENT_INTEGRATION#github-copilot' },
  { name: 'Kiro', link: '/AGENT_INTEGRATION#kiro' },
  { name: 'Warp', link: '/AGENT_INTEGRATION#warp' },
]
</script>

<template>
  <div class="home">
    <!-- Hero -->
    <section class="hero">
      <div class="hero-glow" aria-hidden="true"></div>
      <div class="wrap">
        <p class="hero-new">
          <a :href="latest.link"><b>New in {{ latest.name }}</b> {{ latest.highlights[0] }}</a>
        </p>
        <h1 class="hero-title">One memory for every AI coding tool.</h1>
        <p class="hero-lede">
          traz is an open-source <a href="/context-memory">context memory</a> and MCP server for AI
          coding agents. It records your commits and their work, keeps it on your machine, and hands
          it to whichever tool you open next.
        </p>

        <div class="hero-actions">
          <a class="primary" href="/QUICKSTART">Get started</a>
          <div class="command" :aria-label="`Install command for ${current.label}`">
            <span class="prompt" aria-hidden="true">$</span>
            <code :title="current.command">{{ short }}</code>
            <button
              class="copy-ghost"
              type="button"
              @click="copy(current.command, 'hero')"
              :aria-label="copied === 'hero' ? 'Copied' : 'Copy install command'"
            >
              {{ copied === 'hero' ? 'Copied' : 'Copy' }}
            </button>
          </div>
        </div>
      </div>

      <!-- The handoff: three tools feed one memory; a fourth picks it up. -->
      <figure class="stage" aria-label="Work from Claude Code, git and Grok Build flows into traz, and Codex picks it up in a new session">
        <div class="stage-grid">
          <ol class="lanes">
            <li class="card lane" style="--i: 0">
              <div class="card-head">
                <span class="tool">Claude Code</span>
                <time>10:42</time>
              </div>
              <p class="card-title">Fixed the token refresh race</p>
              <p class="card-meta">
                <span class="kind">Bug fix</span>
                <code>src/auth.rs</code>
                <span class="diff"><span class="add">+18</span> <span class="del">−4</span></span>
              </p>
            </li>
            <li class="card lane" style="--i: 1">
              <div class="card-head">
                <span class="tool">git</span>
                <time>10:44</time>
              </div>
              <p class="card-title">fix: guard token refresh with a mutex</p>
              <p class="card-meta">
                <span class="kind">Commit</span>
                <code>a1b2c3d</code>
                <span>main</span>
              </p>
            </li>
            <li class="card lane" style="--i: 2">
              <div class="card-head">
                <span class="tool">Grok Build</span>
                <time>11:05</time>
              </div>
              <p class="card-title">Keep sessions in SQLite, not Redis</p>
              <p class="card-meta">
                <span class="kind">Decision</span>
                <span>logged with <code>traz_add</code></span>
              </p>
            </li>
          </ol>

          <svg class="wires wires-in" viewBox="0 0 130 348" aria-hidden="true">
            <path pathLength="1" style="--w: 0" d="M6 52H34C82 52 82 174 130 174" />
            <path pathLength="1" style="--w: 1" d="M6 174H130" />
            <path pathLength="1" style="--w: 2" d="M6 296H34C82 296 82 174 130 174" />
            <circle cx="6" cy="52" r="5" />
            <circle cx="6" cy="174" r="5" />
            <circle cx="6" cy="296" r="5" />
          </svg>

          <div class="hub">
            <div class="hub-mark">
              <svg viewBox="137 172 600 560" aria-hidden="true">
                <circle cx="222" cy="243" r="35" />
                <circle cx="652" cy="243" r="35" />
                <circle cx="450" cy="458" r="35" />
                <circle cx="450" cy="660" r="35" />
                <path d="M257 243H617" />
                <path d="M652 278c0 32-22 52-54 52H428c-30 0-48 20-48 50v52c0 14 8 24 22 26" />
                <path d="M450 493v132" />
              </svg>
            </div>
            <div class="hub-label">
              <span class="hub-name">traz</span>
              <code class="hub-file">.traz/traz.db</code>
            </div>
          </div>

          <div class="out">
            <svg class="wires wires-out" viewBox="0 0 112 348" aria-hidden="true">
              <path pathLength="1" style="--w: 3" d="M0 174H106" />
              <circle cx="106" cy="174" r="5" />
            </svg>
            <span class="later">3 hours later</span>
          </div>

          <div class="card session">
            <div class="card-head">
              <span class="tool">Codex</span>
              <span class="new">New session</span>
              <time>14:20</time>
            </div>
            <p class="ask">What was I working on?</p>
            <p class="called">Called <code>traz_boot</code></p>
            <p class="answer">
              You fixed the token refresh race this morning and committed it as
              <code>a1b2c3d</code>. You decided to keep sessions in SQLite. The refresh test
              still needs a run on CI.
            </p>
          </div>
        </div>
      </figure>
      <p class="stage-caption">Codex never saw the morning. traz gave it the timeline.</p>
    </section>

    <!-- Setup -->
    <section class="band">
      <div class="wrap">
        <div class="prose setup-prose">
          <h2>Set up in a minute.</h2>
          <p>
            Run <code>traz init</code> in a project. It creates the timeline, installs git hooks that
            record your commits, and finds your AI coding tools.
          </p>
          <p>
            Say yes once and it connects each of them: the MCP server, the rules its agent reads and,
            for Claude Code, hooks that record every turn that edits files.
          </p>
        </div>
        <pre class="terminal" aria-label="Output of traz init"><code><span class="prompt">$</span> traz init
  <span class="ok">✓</span> Traz initialized
  <span class="ok">✓</span> Git hooks installed in .git/hooks: commits, merges and pulls
    (including PRs merged on GitHub), branch switches and pushes are recorded.

  Connect traz to Claude Code, Codex and OpenCode? [Y/n] y

  <span class="ok">✓</span> Claude Code  MCP server added, work recording hooks added, live status hooks
                 added, CLAUDE.md added
  <span class="ok">✓</span> Codex        MCP server added, live status hooks added, AGENTS.md added
  <span class="ok">✓</span> OpenCode     MCP server added, live status hooks added, AGENTS.md up to date

  Next
  <span class="ok">1.</span> Restart Claude Code, Codex and OpenCode, so that they load traz.
  <span class="ok">2.</span> Run `traz capture --range HEAD~20..HEAD` to add your last 20 commits, so
     that your AI tools know about them.</code></pre>
      </div>
    </section>

    <!-- What gets recorded -->
    <section class="plain">
      <div class="wrap">
        <h2>Recorded as you work.</h2>
        <p class="section-lede">Git and your agents write the timeline while you work.</p>
        <dl class="records">
          <div>
            <dt>Commits</dt>
            <dd>Every commit with its files and diff, and the commits a <code>git pull</code> brings in, so PRs merged on GitHub show up too.</dd>
          </div>
          <div>
            <dt>Agent work</dt>
            <dd>Each Claude Code turn that edits files, with your prompt, its reply and the diff. Other agents record fixes and decisions with <code>traz_add</code>.</dd>
          </div>
          <div>
            <dt>Your notes</dt>
            <dd>Anything you record with <code>traz log</code>. Rough ideas and to-dos go to your <a class="link" href="/guide/notes">internal notes</a> instead.</dd>
          </div>
          <div>
            <dt>Branches</dt>
            <dd>Every event knows its branch, so an agent’s context covers this branch and the ones it came from, not every branch.</dd>
          </div>
        </dl>
      </div>
    </section>

    <!-- Terminal UI -->
    <section class="band">
      <div class="wrap">
        <h2>See it in your terminal.</h2>
        <p class="section-lede"><code>traz tui</code> has a page for each of these, and all of them update while your agents work.</p>
        <SegmentedTabs v-model="shown" class="screen-tabs" :items="screens" label="Pages of the terminal UI" name="screen">
          <TerminalScreen :name="shown" />
          <p class="screen-text">{{ screens.find((s) => s.id === shown).text }}</p>
        </SegmentedTabs>
        <p class="next"><a class="link" href="/guide/terminal-ui">More about the terminal UI</a></p>
      </div>
    </section>

    <!-- Several agents -->
    <section class="plain">
      <div class="wrap">
        <h2>Your agents know about each other.</h2>
        <p class="section-lede">Work with one of them, or with several at once.</p>
        <dl class="records">
          <div>
            <dt>A good start</dt>
            <dd>In its first call, a new chat learns whether your files are behind the remote branch, where the last checkpoint is, and what was done last. That takes about 400 tokens.</dd>
          </div>
          <div>
            <dt>Who else is here</dt>
            <dd>An agent can see which others are at work in the project and which files they changed, so two of them can keep out of each other’s way.</dd>
          </div>
          <div>
            <dt>Who waits for you</dt>
            <dd><code>traz agents</code> shows all of them, in every project: running, waiting for you, done, failed or crashed.</dd>
          </div>
          <div>
            <dt>Notes by number</dt>
            <dd>Tell one agent “note that down for later”, and another one “do n3”.</dd>
          </div>
        </dl>
        <p class="next"><a class="link" href="/guide/agents">More about coding agents</a></p>
      </div>
    </section>

    <!-- Local first -->
    <section class="band">
      <div class="wrap">
        <h2>Stays on your machine.</h2>
        <div class="facts">
          <div>
            <h3>One local file</h3>
            <p>A SQLite database in your project’s <code>.traz</code> folder. No account, no cloud, no telemetry, and it works offline.</p>
          </div>
          <div>
            <h3>Secrets stay out</h3>
            <p>Keys, tokens and passwords that traz recognises are hidden before anything is stored. <code>traz scrub</code> removes older ones.</p>
          </div>
          <div>
            <h3>Asks before it deletes</h3>
            <p>traz lists what a command would delete, waits for your yes, and takes a backup first.</p>
          </div>
          <div>
            <h3>Survives a clean-up</h3>
            <p>A daily copy outside of the project brings your memory back after <code>git clean -xdf</code>.</p>
          </div>
          <div>
            <h3>Search that understands</h3>
            <p>Full-text search out of the box, plus search by meaning with an optional local model.</p>
          </div>
          <div>
            <h3>Yours to take</h3>
            <p><code>traz export</code> writes every event as JSON. The code is open, under the MIT license.</p>
          </div>
        </div>
        <p class="next"><a class="link" href="/why-traz">Why traz, and when you don’t need it</a></p>
      </div>
    </section>

    <!-- Tools -->
    <section class="plain">
      <div class="wrap">
        <h2>Works with the tools you already use.</h2>
        <ul class="tools">
          <li v-for="tool in tools" :key="tool.name"><a :href="tool.link">{{ tool.name }}</a></li>
        </ul>
        <p class="section-lede">And any other tool that supports MCP.</p>
        <p class="next">
          <a class="link" href="/SHARED_MEMORY">How to share memory between Claude Code, Codex and Grok Build</a>
        </p>
      </div>
    </section>

    <!-- Install -->
    <section class="band install" id="install">
      <div class="wrap">
        <h2>Install traz.</h2>
        <SegmentedTabs v-model="selected" class="install-tabs" :items="installs" label="Install method" name="install">
          <div class="install-panel">
            <pre><code>{{ current.command }}</code></pre>
            <button class="copy" type="button" @click="copy(current.command, 'install')">
              {{ copied === 'install' ? 'Copied' : 'Copy' }}
            </button>
          </div>
        </SegmentedTabs>
        <p class="next">Then run <code>traz init</code> in your project. It connects your AI tools too.</p>
        <p class="next"><a class="link" href="/QUICKSTART">Read the quickstart</a></p>
      </div>
    </section>
    <p class="sr-only" aria-live="polite">{{ copied ? 'Copied to clipboard' : '' }}</p>
  </div>
</template>

<style scoped>
.home {
  --gap: clamp(72px, 11vw, 136px);
}

.wrap {
  max-width: 980px;
  margin: 0 auto;
  padding: 0 24px;
}

h2 {
  margin: 0;
  border: 0;
  padding: 0;
  font-size: clamp(32px, 4.6vw, 48px);
  line-height: 1.08;
  font-weight: 600;
  letter-spacing: -0.028em;
  color: var(--vp-c-text-1);
}

h3 {
  margin: 0 0 8px;
  font-size: 19px;
  line-height: 1.3;
  font-weight: 600;
  letter-spacing: -0.01em;
}

p {
  margin: 0;
}

code {
  font-family: var(--vp-font-family-mono);
  font-size: 0.9em;
}

.prose code,
.records code,
.facts code,
.section-lede code,
.next code {
  padding: 1px 6px;
  border-radius: 6px;
  background: var(--traz-code-bg);
}

.link {
  color: var(--vp-c-brand-1);
  font-weight: 500;
  text-decoration: none;
}
.link:hover {
  text-decoration: underline;
  text-underline-offset: 3px;
}

/* Hero */
.hero {
  position: relative;
  padding: clamp(56px, 8vw, 96px) 0 var(--gap);
  text-align: center;
  overflow: hidden;
}

/* A faint violet light above the headline, the only wash on the page */
.hero-glow {
  position: absolute;
  inset: -240px 0 auto;
  height: 720px;
  background: radial-gradient(50% 50% at 50% 50%, var(--traz-glow), transparent 70%);
  pointer-events: none;
}

.hero .wrap {
  position: relative;
}

.hero-new {
  margin-bottom: 24px;
  font-size: 15px;
  text-wrap: balance;
}
.hero-new a {
  color: var(--vp-c-text-2);
  text-decoration: none;
}
.hero-new b {
  margin-right: 4px;
  font-weight: 550;
  color: var(--vp-c-brand-1);
}
.hero-new a:hover b {
  text-decoration: underline;
  text-underline-offset: 3px;
}

.hero-title {
  margin: 0 auto;
  max-width: 13ch;
  font-size: clamp(46px, 8vw, 88px);
  line-height: 1;
  font-weight: 650;
  letter-spacing: -0.045em;
  color: var(--vp-c-text-1);
  text-wrap: balance;
}

.hero-lede {
  margin: 28px auto 0;
  max-width: 32em;
  font-size: clamp(18px, 2.1vw, 21px);
  line-height: 1.5;
  color: var(--vp-c-text-2);
  text-wrap: pretty;
}
.hero-lede a {
  color: inherit;
  text-decoration: underline;
  text-decoration-color: var(--vp-c-divider);
  text-underline-offset: 4px;
}
.hero-lede a:hover {
  color: var(--vp-c-brand-1);
}

.hero-actions {
  margin-top: 40px;
  display: flex;
  flex-wrap: wrap;
  gap: 12px;
  align-items: center;
  justify-content: center;
}

.primary {
  display: inline-flex;
  align-items: center;
  height: 48px;
  padding: 0 26px;
  border-radius: 999px;
  font-size: 16px;
  font-weight: 550;
  color: var(--traz-on-brand);
  background: var(--vp-c-brand-1);
  text-decoration: none;
  transition: background-color 0.15s ease, transform 0.15s ease;
}
.primary:hover {
  background: var(--vp-c-brand-2);
}
.primary:active {
  transform: scale(0.98);
}

.command {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  max-width: 100%;
  height: 48px;
  padding: 0 6px 0 20px;
  border: 1px solid var(--vp-c-divider);
  border-radius: 999px;
  background: color-mix(in srgb, var(--vp-c-bg) 70%, transparent);
  -webkit-backdrop-filter: blur(12px);
  backdrop-filter: blur(12px);
}
.command .prompt {
  font-family: var(--vp-font-family-mono);
  font-size: 14px;
  color: var(--vp-c-text-3);
  user-select: none;
}
.command code {
  font-size: 14px;
  color: var(--vp-c-text-1);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.copy-ghost {
  flex: none;
  height: 36px;
  padding: 0 14px;
  border-radius: 999px;
  font-size: 13px;
  font-weight: 500;
  color: var(--vp-c-text-1);
  background: var(--vp-c-bg-soft);
  transition: background-color 0.15s ease;
}
.copy-ghost:hover {
  background: var(--vp-c-default-soft, var(--vp-c-gutter));
}

.copy {
  flex: none;
  padding: 7px 14px;
  border-radius: 999px;
  font-size: 13px;
  font-weight: 500;
  color: var(--traz-on-brand);
  background: var(--vp-c-brand-1);
  transition: background-color 0.15s ease;
}
.copy:hover {
  background: var(--vp-c-brand-2);
}

/* Stage: the handoff, drawn like a git graph in the logo's line */
.stage {
  position: relative;
  width: min(1120px, calc(100% - 48px));
  margin: clamp(48px, 6vw, 72px) auto 0;
  padding: 56px 44px;
  border: 1px solid var(--traz-stage-border);
  border-radius: 28px;
  background: var(--traz-stage-bg);
  text-align: left;
  overflow: hidden;
  isolation: isolate;
}

/* Dot grid, like a circuit board, fading out toward the edges */
.stage::before {
  content: '';
  position: absolute;
  inset: 0;
  z-index: -1;
  background-image: radial-gradient(circle, var(--traz-dot) 1px, transparent 1.4px);
  background-size: 22px 22px;
  -webkit-mask-image: radial-gradient(70% 80% at 50% 50%, #000 20%, transparent 80%);
  mask-image: radial-gradient(70% 80% at 50% 50%, #000 20%, transparent 80%);
}

/* Light gathering where the work meets */
.stage::after {
  content: '';
  position: absolute;
  left: 50%;
  top: 50%;
  z-index: -1;
  width: 520px;
  height: 520px;
  transform: translate(-46%, -50%);
  background: radial-gradient(closest-side, var(--traz-glow-strong), transparent);
  pointer-events: none;
}

.stage-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 130px 88px 112px minmax(0, 1.08fr);
  align-items: center;
}

.lanes {
  display: grid;
  grid-template-rows: repeat(3, 104px);
  gap: 18px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.card {
  border: 1px solid var(--traz-card-border);
  border-radius: 16px;
  background: var(--traz-card-bg);
  box-shadow: var(--traz-card-shadow);
}

.lane {
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 4px;
  padding: 0 18px;
  min-width: 0;
}

.card-head {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
}
.card-head time {
  margin-left: auto;
  color: var(--vp-c-text-3);
  font-variant-numeric: tabular-nums;
}

.tool {
  font-weight: 600;
  color: var(--vp-c-text-1);
}

.card-title {
  font-size: 15px;
  font-weight: 500;
  line-height: 1.4;
  color: var(--vp-c-text-1);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.card-meta {
  display: flex;
  align-items: center;
  gap: 10px;
  font-size: 12px;
  color: var(--vp-c-text-2);
  white-space: nowrap;
  overflow: hidden;
}
.card-meta code {
  font-size: 12px;
}

.kind {
  padding: 1px 8px;
  border-radius: 999px;
  font-weight: 500;
  color: var(--vp-c-brand-1);
  background: var(--vp-c-brand-soft);
}

.diff {
  font-family: var(--vp-font-family-mono);
  font-variant-numeric: tabular-nums;
}
.add {
  color: var(--traz-add);
}
.del {
  color: var(--traz-del);
}

.wires {
  display: block;
  width: 100%;
  height: 348px;
  overflow: visible;
}
.wires path {
  fill: none;
  stroke: var(--traz-violet);
  stroke-width: 3;
  stroke-linecap: round;
}
.wires circle {
  fill: var(--traz-card-bg);
  stroke: var(--traz-violet);
  stroke-width: 3;
}

.hub {
  position: relative;
  display: flex;
  justify-content: center;
}

.hub-label {
  position: absolute;
  top: calc(100% + 18px);
  left: 50%;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 2px;
  transform: translateX(-50%);
}

.out {
  position: relative;
}

.later {
  position: absolute;
  left: 50%;
  top: calc(50% - 30px);
  transform: translateX(-50%);
  font-size: 11px;
  font-weight: 500;
  color: var(--vp-c-text-3);
  white-space: nowrap;
}

.hub-mark {
  display: grid;
  place-items: center;
  width: 88px;
  height: 88px;
  border-radius: 26px;
  background: linear-gradient(155deg, #8c82ff, #5b4fdf);
  box-shadow:
    0 0 0 8px var(--vp-c-brand-soft),
    0 18px 40px -8px rgba(91, 79, 223, 0.55);
}
.hub-mark svg {
  width: 52px;
  height: 52px;
  fill: none;
  stroke: #fff;
  stroke-width: 34;
  stroke-linecap: round;
  stroke-linejoin: round;
}

.hub-name {
  font-size: 15px;
  font-weight: 600;
  color: var(--vp-c-text-1);
}
.hub-file {
  font-size: 11px;
  color: var(--vp-c-text-3);
  white-space: nowrap;
}

.session {
  padding: 20px 20px 22px;
  min-width: 0;
}

.new {
  padding: 1px 8px;
  border-radius: 999px;
  font-size: 12px;
  font-weight: 500;
  color: var(--vp-c-brand-1);
  background: var(--vp-c-brand-soft);
}

.ask {
  width: fit-content;
  margin: 16px 0 0 auto;
  padding: 9px 15px;
  border-radius: 18px 18px 6px 18px;
  font-size: 15px;
  color: var(--traz-on-brand);
  background: var(--vp-c-brand-1);
}

.called {
  margin-top: 14px;
  font-size: 12px;
  color: var(--vp-c-text-3);
}
.called code {
  font-size: 12px;
  color: var(--vp-c-text-2);
}

.answer {
  margin-top: 6px;
  font-size: 15px;
  line-height: 1.55;
  color: var(--vp-c-text-1);
}
.answer code {
  font-size: 13px;
  padding: 1px 5px;
  border-radius: 5px;
  background: var(--traz-code-bg);
}

.stage-caption {
  margin-top: 24px;
  font-size: 15px;
  color: var(--vp-c-text-2);
}

/* One orchestrated moment on load: work arrives, flows in, flows out. */
@media (prefers-reduced-motion: no-preference) {
  .lane {
    animation: arrive 0.6s cubic-bezier(0.22, 1, 0.36, 1) both;
    animation-delay: calc(0.2s + var(--i) * 0.14s);
  }
  .wires path {
    stroke-dasharray: 1;
    animation: draw 0.7s cubic-bezier(0.65, 0, 0.35, 1) both;
    animation-delay: calc(0.75s + var(--w) * 0.12s);
  }
  .wires-out path {
    animation-delay: 1.55s;
  }
  .wires circle {
    animation: fade 0.3s ease both;
    animation-delay: 0.7s;
  }
  .wires-out circle {
    animation-delay: 2s;
  }
  .later {
    animation: fade 0.5s ease 1.75s both;
  }
  .hub-mark {
    animation: hub 0.7s cubic-bezier(0.22, 1, 0.36, 1) 1.2s both;
  }
  .session {
    animation: arrive 0.6s cubic-bezier(0.22, 1, 0.36, 1) 1.95s both;
  }
  .session .called,
  .session .answer {
    animation: fade 0.5s ease 2.5s both;
  }
  .stage-caption {
    animation: fade 0.6s ease 2.8s both;
  }
}

@keyframes draw {
  from { stroke-dashoffset: 1; }
  to { stroke-dashoffset: 0; }
}

@keyframes arrive {
  from { opacity: 0; transform: translateY(8px); }
  to { opacity: 1; transform: none; }
}

@keyframes fade {
  from { opacity: 0; }
  to { opacity: 1; }
}

@keyframes hub {
  0% { transform: scale(0.9); box-shadow: 0 0 0 0 var(--vp-c-brand-soft), 0 18px 40px -8px rgba(91, 79, 223, 0); }
  60% { transform: scale(1.04); }
  100% { transform: none; }
}

/* Narrow screens: the same story, top to bottom */
@media (max-width: 960px) {
  .stage {
    padding: 28px 20px;
    border-radius: 22px;
  }
  .stage-grid {
    grid-template-columns: minmax(0, 1fr);
    justify-items: stretch;
  }
  .lanes {
    grid-template-rows: none;
    gap: 12px;
  }
  .lane {
    padding: 14px 16px;
  }
  .card-title {
    white-space: normal;
  }
  .wires {
    display: none;
  }
  .hub {
    position: relative;
    flex-direction: row;
    justify-content: center;
    gap: 12px;
    padding: 44px 0;
  }
  .hub::before,
  .hub::after {
    content: '';
    position: absolute;
    left: 50%;
    width: 3px;
    height: 36px;
    margin-left: -1.5px;
    border-radius: 3px;
    background: var(--traz-violet);
  }
  .hub::before {
    top: 4px;
  }
  .hub::after {
    bottom: 4px;
  }
  .hub-mark {
    width: 56px;
    height: 56px;
    border-radius: 17px;
    box-shadow: 0 0 0 6px var(--vp-c-brand-soft);
  }
  .hub-mark svg {
    width: 34px;
    height: 34px;
  }
  .hub {
    align-items: center;
  }
  .hub-label {
    top: 50%;
    left: calc(50% + 42px);
    transform: translateY(-50%);
    align-items: flex-start;
  }
  .out {
    display: none;
  }
  .stage::after {
    width: 360px;
    height: 360px;
    transform: translate(-50%, -50%);
  }
  .stage-caption {
    padding: 0 24px;
  }
}

/* Sections */
.band,
.plain {
  padding: var(--gap) 0;
}
.band {
  background: var(--vp-c-bg-alt);
}

.section-lede {
  margin-top: 16px;
  max-width: 34em;
  font-size: 19px;
  line-height: 1.5;
  color: var(--vp-c-text-2);
}

.setup-prose {
  max-width: 40em;
}

.setup-prose + .terminal {
  margin-top: 40px;
}

.terminal .dim {
  color: #8e8e93;
}

.prose p {
  margin-top: 16px;
  font-size: 17px;
  line-height: 1.6;
  color: var(--vp-c-text-2);
}

.terminal {
  margin: 0;
  padding: 22px 24px;
  border-radius: 16px;
  overflow-x: auto;
  font-family: var(--vp-font-family-mono);
  font-size: 13px;
  line-height: 1.7;
  color: #e8e8ed;
  background: #1d1d1f;
}
.terminal code {
  font-size: inherit;
}
.terminal .prompt {
  color: #8e8e93;
  user-select: none;
}
.terminal .ok {
  color: #a49cff;
}

.records {
  margin: 48px 0 0;
  border-top: 1px solid var(--vp-c-divider);
}
.records > div {
  display: grid;
  grid-template-columns: 200px minmax(0, 1fr);
  gap: 24px;
  padding: 24px 0;
  border-bottom: 1px solid var(--vp-c-divider);
}
.records dt {
  font-size: 19px;
  font-weight: 600;
  color: var(--vp-c-text-1);
}
.records dd {
  margin: 0;
  max-width: 36em;
  font-size: 17px;
  line-height: 1.55;
  color: var(--vp-c-text-2);
}

.facts {
  margin-top: 48px;
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 48px 40px;
}
.facts p {
  font-size: 17px;
  line-height: 1.55;
  color: var(--vp-c-text-2);
}

.tools {
  margin: 40px 0 0;
  padding: 0;
  list-style: none;
  display: flex;
  flex-wrap: wrap;
  gap: 10px 32px;
}
.tools li {
  font-size: clamp(18px, 2.2vw, 22px);
  font-weight: 500;
  letter-spacing: -0.012em;
  color: var(--vp-c-text-1);
}
.tools a {
  color: inherit;
  text-decoration: none;
}
.tools a:hover {
  color: var(--vp-c-brand-1);
}
.tools + .section-lede {
  margin-top: 24px;
  font-size: 17px;
}

/* Tabs */
.screen-tabs,
.install-tabs {
  margin-top: 36px;
}
.screen-text {
  font-size: 17px;
  color: var(--vp-c-text-2);
}

/* Install */
.install-panel {
  margin-top: 16px;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 14px 14px 14px 20px;
  border: 1px solid var(--vp-c-divider);
  border-radius: 14px;
  background: var(--vp-c-bg);
}
.install-panel pre {
  flex: 1;
  margin: 0;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font-size: 14px;
  line-height: 1.6;
  color: var(--vp-c-text-1);
}

.next {
  margin-top: 20px;
  font-size: 17px;
  color: var(--vp-c-text-2);
}
.records + .next,
.facts + .next {
  margin-top: 40px;
}
.next + .next {
  margin-top: 8px;
}

button:focus-visible,
a:focus-visible {
  outline: 2px solid var(--vp-c-brand-1);
  outline-offset: 2px;
}

.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip: rect(0 0 0 0);
  white-space: nowrap;
}

@media (max-width: 760px) {
  .facts {
    grid-template-columns: 1fr;
    gap: 32px;
  }
  .records > div {
    grid-template-columns: 1fr;
    gap: 6px;
  }
  .command code {
    font-size: 13px;
  }
  .terminal {
    font-size: 11.5px;
    padding: 18px;
  }
}
</style>
