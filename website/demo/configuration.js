import { bar, desktop } from './examples.js'

const terminal = `<div class="example-pane">
  <div class="sample-title">⠿ ~/ratspace</div>
  <div class="example-body"><b>❯</b> git status<br>On branch <strong>main</strong><br><br><b>modified:</b> src/lib.rs<br><span class="prompt">❯ ▎</span></div>
</div>`
const explorer = `<div class="example-pane">
  <div class="sample-title">⠿ Explorer</div>
  <div class="example-body"><strong>▾ src/</strong><br><mark>  lib.rs</mark>  main.rs<br>Cargo.toml<br>README.md</div>
</div>`

const config = desktop('config-demo', `
  <div class="example-config">
    <div class="sample-title">⠿ ratspace config</div>
    <div class="theme-panel">
      <label>Themes<select size="7" aria-label="Theme"><option selected>ratspace</option></select></label>
      <div class="live-palette">Live preview
        <div class="example-tiles">${terminal}${explorer}</div>
        <div class="swatches" aria-hidden="true"></div>
      </div>
    </div>
    <label class="example-setting">Pane border
      <select><option>rounded</option><option>plain</option><option>double</option><option>thick</option><option>none</option></select>
    </label>
  </div>`)
const theme = config.querySelector('.theme-panel select')
const border = config.querySelector('.example-setting select')
border.onchange = () => config.dataset.border = border.value

// Use the same Base16 presets as the editor.
const presets = new Map([['ratspace', '#111827 #1b2534 #27384d #74879a #8a9aaa #d6deeb #cbd5e1 #ffffff #ef5350 #ffca76 #ecc48d #addb67 #7fdbca #82aaff #c792ea #ff6b6b']])
function preview() {
  const colors = presets.get(theme.value).split(' ')
  const screen = config.querySelector('.sample-desktop')
  for (const [name, i] of Object.entries({ bg: 0, panel: 1, title: 2, line: 3, text: 5, gold: 10, green: 11, blue: 13 })) {
    screen.style.setProperty('--demo-' + name, colors[i])
  }
  config.querySelector('.swatches').replaceChildren(...colors.slice(8).map(color => {
    const swatch = document.createElement('span')
    swatch.style.background = color
    return swatch
  }))
}
preview()
theme.onchange = preview
fetch(new URL('palettes.txt', import.meta.url)).then(response => response.text()).then(text => {
  for (const line of text.trim().split('\n')) {
    const [name, colors] = line.split('|')
    if (!colors) continue
    presets.set(name, colors)
    theme.add(new Option(name))
  }
})

const status = desktop('status-bar-demo', `
  ${bar(true)}
  <div class="battery-info" hidden>Battery · 72%<meter min="0" max="100" value="72"></meter>3h 25m remaining</div>
  <div class="example-tiles" aria-live="polite"></div>`)
const views = [
  terminal + explorer,
  `<div class="example-pane"><div class="sample-title">⠿ Runner</div>
    <div class="example-body"><b>❯</b> cargo test<br>Running 12 tests<br><strong>12 passed</strong> · 0 failed</div></div>`,
  `<div class="example-pane"><div class="sample-title">⠿ Diff · src/lib.rs</div>
    <div class="example-body">@@ -1 +1 @@<br><del>- let retries = 0;</del><br><strong>+ let retries = 3;</strong></div></div>`
]
const tabs = status.querySelectorAll('.example-tabs button')
tabs.forEach((tab, i) => tab.onclick = () => {
  for (const button of tabs) button.setAttribute('aria-pressed', button === tab)
  status.querySelector('.example-tiles').innerHTML = views[i]
})
tabs[0].click()
const battery = status.querySelector('.charge')
const info = status.querySelector('.battery-info')
battery.setAttribute('aria-label', 'Battery details, 72%')
function showInfo(show) {
  info.hidden = !show
  battery.setAttribute('aria-expanded', show)
}
battery.onmouseenter = battery.onfocus = () => showInfo(true)
battery.onmouseleave = battery.onblur = () => showInfo(false)
battery.onclick = () => showInfo(true)
battery.onkeydown = event => { if (event.key === 'Escape') showInfo(false) }
status.insertAdjacentHTML('beforeend', `<div class="sample-actions">
  <button aria-pressed="true">Top bar</button><button aria-pressed="false">Compact bottom bar</button>
</div>`)
const layouts = status.querySelectorAll('.sample-actions button')
layouts.forEach((button, i) => button.onclick = () => {
  for (const layout of layouts) layout.setAttribute('aria-pressed', button === layout)
  status.classList.toggle('compact', i === 1)
  status.querySelector('.example-clock').textContent = i ? 'Friday 14:32' : '14:32:05'
})

const lock = desktop('screen-lock-demo', `
  <div class="lock-scene" data-scene="saturn">
    <div class="planet"></div>
    <div class="galaxy"><canvas width="920" height="920"></canvas></div>
    <div class="ascii-logo" aria-label="Ratspace"></div>
  </div>`)
lock.querySelector('.ascii-logo').textContent = [
  '               __',
  '   _________ _/ /__________  ____ _________',
  '  / ___/ __ `/ __/ ___/ __ \\/ __ `/ ___/ _ \\',
  ' / /  / /_/ / /_(__  ) /_/ / /_/ / /__/  __/',
  '/_/   \\__,_/\\__/____/ .___/\\__,_/\\___/\\___/',
  '                   /_/'
].join('\n')

// Draw once, then rotate the star field with the compositor.
function drawGalaxy(canvas) {
  const ctx = canvas.getContext('2d')
  ctx.translate(460, 460)
  for (let i = 0; i < 18000; i++) {
    const r = 430 * Math.random() ** 2
    const a = i * 2 * Math.PI / 3 - r / 95 + Math.random() * .92
    ctx.fillStyle = r < 100 ? '#ffe0aa' : i % 2 ? '#83baff' : '#ae97ff'
    ctx.globalAlpha = Math.random() * .85
    ctx.fillRect(r * Math.cos(a), r * Math.sin(a) + 32 * (Math.random() - .5), 1.8, 1.8)
  }
}
lock.insertAdjacentHTML('beforeend', `<div class="sample-actions">
  <button aria-pressed="true">Saturn</button><button aria-pressed="false">Galaxy</button><button aria-pressed="false">Eclipse</button>
</div>`)
const scenes = lock.querySelectorAll('button')
const galaxy = lock.querySelector('canvas')
for (const button of scenes) button.onclick = () => {
  for (const scene of scenes) scene.setAttribute('aria-pressed', scene === button)
  const name = button.textContent.toLowerCase()
  lock.querySelector('.lock-scene').dataset.scene = name
  if (name === 'galaxy' && !galaxy.dataset.ready) {
    drawGalaxy(galaxy)
    galaxy.dataset.ready = 'true'
  }
}
