const $ = selector => document.querySelector(selector)

// Share the docs' saved theme. Leave the other mdBook palettes alone until clicked.
const root = document.documentElement
const toggle = document.createElement('button')
toggle.type = 'button'
toggle.className = 'theme-toggle'
toggle.innerHTML = `<svg width="22" height="22" viewBox="0 0 24 24" fill="none"
  stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
  <g class="theme-sun">
    <circle cx="12" cy="12" r="4.5"/>
    <path d="M12 1v2m0 18v2M1 12h2m18 0h2M4.2 4.2l1.5 1.5m12.6 12.6 1.5 1.5m0-15.6-1.5 1.5M5.7 18.3l-1.5 1.5"/>
  </g>
  <g class="theme-moon">
    <path d="M21 14A9.2 9.2 0 0 1 10 3a9.2 9.2 0 1 0 11 11Z"/>
    <path d="M17 2v6m-3-3h6"/>
  </g>
</svg>`
$('header nav').append(toggle)

function setTheme(light) {
  root.classList.toggle('light', light)
  toggle.title = light ? 'Switch to dark theme' : 'Switch to light theme'
  toggle.setAttribute('aria-label', toggle.title)
  $('meta[name="theme-color"]').content = getComputedStyle(root).getPropertyValue('--bg').trim()
  paint()
}

toggle.addEventListener('click', () => {
  const light = !root.classList.contains('light')
  setTheme(light)
  try { localStorage.setItem('mdbook-theme', light ? 'light' : 'navy') } catch {}
})

addEventListener('storage', event => {
  if (event.key === 'mdbook-theme') setTheme(event.newValue === 'light')
})
// Returning from the docs can restore this page without reloading it.
addEventListener('pageshow', event => {
  if (event.persisted) {
    try { setTheme(localStorage.getItem('mdbook-theme') === 'light') } catch {}
  }
})

// Render at the desktop's twinkle cadence. Keep the sky still when the tab is hidden.
const sky = $('#stars')
const ctx = sky.getContext('2d')
const reduced = matchMedia('(prefers-reduced-motion: reduce)')
let stars = []
let timer

function paint() {
  const light = root.classList.contains('light')
  const bright = light ? '#d38a18' : '#ffcd82'
  const dim = light ? '#809abe' : '#9ebadc'
  const phase = performance.now() / 1200
  ctx.clearRect(0, 0, sky.width, sky.height)
  for (const { x, y, size, offset, speed } of stars) {
    ctx.globalAlpha = .44 + .34 * Math.sin(offset + phase * speed)
    ctx.fillStyle = size === 3 ? bright : dim
    ctx.fillRect(x, y, size, size)
    if (size === 3) {
      ctx.fillRect(x + 1, y - 3, 1, 9)
      ctx.fillRect(x - 3, y + 1, 9, 1)
    }
  }
}

function resize() {
  sky.width = innerWidth
  sky.height = innerHeight
  stars = Array.from({ length: Math.min(700, sky.width * sky.height / 3900) }, () => ({
    x: Math.floor(Math.random() * sky.width),
    y: Math.floor(Math.random() * sky.height),
    size: Math.random() > .955 ? 3 : Math.random() > .8 ? 2 : 1,
    offset: Math.random() * Math.PI * 2,
    speed: .5 + Math.random()
  }))
  paint()
}

function twinkle() {
  clearInterval(timer)
  if (!document.hidden && !reduced.matches) timer = setInterval(paint, 150)
}

setTheme(root.classList.contains('light'))
resize()
twinkle()
addEventListener('resize', resize)
reduced.addEventListener('change', twinkle)
document.addEventListener('visibilitychange', twinkle)
