// Rebuild the cell grids with cargo test -p ratspace --test component_demos -- --ignored.
// Each frame references shared rows of [column, style, text] runs.
const { frames, rows, styles } = await fetch(new URL('component-frames.json', import.meta.url)).then(r => r.json())
const colors = styles.map(([fg, bg, flags]) =>
  'color:' + (fg || 'inherit') + ';background:' + bg + (flags & 1 ? ';font-weight:bold' : ''))

export function pane(name, initial, actions, update, aliases = {}) {
  const demo = document.querySelector('[data-example="' + name + '"]')
  if (!demo) return
  const id = { 'processes-and-ports': 'processes', 'emoji-picker': 'emoji' }[name] ?? name
  const title = id === 'processes' ? 'Processes' : document.getElementById(name).textContent
  demo.setAttribute('role', 'group')
  demo.setAttribute('aria-label', title + ' example')
  demo.innerHTML = `
    <div class="sample-desktop">
      <svg viewBox="0 0 900 540" preserveAspectRatio="xMidYMid slice" aria-hidden="true">
        <use href="../architecture/desktop.svg#skyline"/>
      </svg>
      <div class="sample-pane" tabindex="0" role="group">
        <div class="sample-title"></div>
        <div class="sample-grid" aria-live="polite" aria-atomic="true"></div>
      </div>
    </div>
    <div class="sample-actions"></div>`
  const terminal = demo.querySelector('.sample-pane')
  const grid = demo.querySelector('.sample-grid')
  const controls = demo.querySelector('.sample-actions')
  terminal.setAttribute('aria-label', title + ' demo')
  const project = ['explorer', 'diff', 'watcher', 'runner', 'worktrees'].includes(id)
  terminal.firstElementChild.textContent = '⠿ ' + title + (project ? ' • ~/orbit' : '')
  let state = initial
  let width
  let mounted = false
  let bindings = []

  function draw(next = state) {
    state = next
    const view = aliases[state] || state
    const frame = frames[id][width][view]
    terminal.style.setProperty('--cols', width)
    // Reserve the exact grid height so following a fragment never shifts the page.
    grid.style.height = frame.rows.length + 'lh'
    if (mounted) paint(frame, view)
    bindings = actions(state)
    const active = controls.contains(document.activeElement)
    const previous = document.activeElement.dataset.key
    controls.replaceChildren()
    for (const [key, label, action] of bindings) {
      const button = document.createElement('button')
      button.type = 'button'
      button.dataset.key = key
      if (key) {
        const kbd = document.createElement('kbd')
        kbd.textContent = ({ ' ': 'Space', ArrowDown: '↓', ArrowUp: '↑', ArrowRight: '→', ArrowLeft: '←', Escape: 'Esc' })[key] || key
        button.append(kbd)
      }
      button.append(label)
      button.onclick = () => apply(action)
      controls.append(button)
    }
    if (active) {
      const match = [...controls.children].find(button => button.dataset.key === previous) || controls.firstChild
      match.focus({ preventScroll: true })
    }
  }

  function paint(frame, view) {
    const lines = frame.rows.map((index, i) => {
      const row = document.createElement('div')
      for (const [x, style, text] of rows[index]) {
        const run = document.createElement('span')
        run.style.cssText = colors[style] + ';left:' + x + 'ch'
        run.textContent = text
        row.append(run)
      }
      // A narrow Ratatui pane can end halfway through a shortcut. Keep whole hints.
      if (width === 38 && i === frame.rows.length - 1) {
        const last = row.lastElementChild
        const full = rows[frames[id][72][view].rows.at(-1)].at(-1)?.[2]
        if (last && full?.startsWith(last.textContent) && /^\S/.test(full.slice(last.textContent.length))) {
          last.textContent = last.textContent.replace(/  +[^ ]+( [^ ]*)?$/, '')
        }
      }
      return row
    })
    const editing = grid.contains(document.activeElement)
    grid.replaceChildren(...lines)
    if (editing) terminal.focus({ preventScroll: true })
    if (frame.image) {
      const [x, y, w, h] = frame.image
      const image = new Image()
      image.src = id === 'notifications' ? '../demo/banner-' + width + '.png' : '../assets/ratspace-social.png'
      image.alt = id === 'notifications' ? 'Ratspace build complete. All 28 tests passed.' : 'Ratspace with its astronaut mascot'
      image.style.cssText = `left:${x}ch;top:${y}lh;width:${w}ch;height:${h}lh`
      grid.append(image)
    }
    update?.(lines, state, draw)
  }

  function apply(action) {
    draw(typeof action === 'function' ? action() : action)
  }

  demo.addEventListener('keydown', event => {
    // Tab always moves focus through the page, including controls labelled Tab.
    if (event.key === 'Tab' || event.metaKey || event.altKey || event.defaultPrevented) return
    if (event.target.matches('button') && event.key === 'Enter') return
    if (event.target.matches('input, textarea') && !['Enter', 'Escape'].includes(event.key)) return
    const shortcut = event.ctrlKey ? 'Ctrl+' + event.key.toUpperCase() : event.key
    const binding = bindings.find(([key]) => key === shortcut)
    if (binding) {
      event.preventDefault()
      event.stopPropagation()
      apply(binding[2])
    }
  })
  const resize = new ResizeObserver(([entry]) => {
    const cols = entry.contentRect.width < 545 ? 38 : 72
    if (cols === width) return
    width = cols
    draw()
  })
  // Other components can update this pane's state before it enters the viewport.
  const observer = new IntersectionObserver(([entry]) => {
    if (!entry.isIntersecting) return
    observer.disconnect()
    mounted = true
    if (width) draw()
  }, { rootMargin: '350px 0px' })
  observer.observe(demo)
  resize.observe(demo)
  return { draw, get state() { return state } }
}
