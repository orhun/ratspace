import { bar, desktop } from './examples.js'

// The reference table is also the list of supported examples.
const connections = new Map()
const names = cell => cell.split(/, | or /)
for (const row of document.querySelectorAll('#component-actions tbody tr')) {
  const [senders, receivers] = row.cells[0].textContent.trim().split(' → ')
  if (!receivers) continue
  for (const sender of names(senders)) {
    if (!connections.has(sender)) connections.set(sender, new Map())
    for (const receiver of names(receivers)) connections.get(sender).set(receiver, row.cells[1])
  }
}

const send = {
  Watcher: ['Save file', 'src/**/*.rs', 'Changed src/lib.rs'],
  Runner: ['Run tests', 'cargo test', '12 passed · exit 0'],
  Notifications: ['Receive message', 'Filter · Builds', 'Build complete'],
  Explorer: ['Select file', '▾ src/', '  lib.rs   M'],
  Voice: ['Publish transcript', 'Transcript', 'Review the patch'],
  'Window Capture': ['Capture window', 'Firefox', 'screenshot.png'],
  'Prompt Builder': ['Publish prompt', 'Review the patch', 'Review and test it'],
  Spacebar: ['Change charge', 'Battery', '72% → 71%']
}

const receive = {
  Runner: ['Auto-run on', 'cargo test', '✓ 12 tests passed'],
  Notifications: ['Watcher', 'src/lib.rs changed'],
  Explorer: ['Refreshed', '▾ src/', '  lib.rs   M'],
  Diff: ['src/lib.rs', '− retries = 0', '+ retries = 3'],
  Worktrees: ['Refreshed', '● main', '  1 modified file'],
  'Prompt Builder': ['{{text}}', 'Review the patch']
}

function example(source, target) {
  const [action, ...input] = send[source]
  let output = receive[target]
  if (source === 'Runner') {
    if (target === 'Runner') output = ['Auto-run on', 'cargo build', '✓ Finished']
    if (target === 'Notifications') output = ['cargo test', 'Exit 0 · 1.2s']
    if (target === 'Prompt Builder') {
      input[1] = 'test failed · exit 101'
      output = ['Explain {{errors}}', 'Explain test failed']
    }
  }
  if (source === 'Notifications') output = ['Auto-run on', 'mpv ping.ogg', '✓ Finished']
  if (source === 'Window Capture') output = ['Review {{screenshot}}', 'Attached screenshot.png']
  if (source === 'Prompt Builder') output = ['Compare prompts', '− Review the patch', '+ Review and test it']
  if (source === 'Spacebar') output = {
    Runner: ['Auto-run on', 'echo $RATSPACE_PERCENT', '71'],
    Notifications: ['Battery', '71%'],
    'Prompt Builder': ['Charge at {{text}}', 'Charge at 71%']
  }[target]
  return { action, input, output }
}

const pair = desktop('connection-demo', `
  <div class="example-flow">
    <div class="example-pane">
      <label>From<select aria-label="First component"></select></label>
      <div class="example-body"></div>
    </div>
    <div class="example-wire" aria-hidden="true"></div>
    <div class="example-pane">
      <label>To<select aria-label="Second component"></select></label>
      <div class="example-body"></div>
    </div>
  </div>`)
pair.insertAdjacentHTML('beforeend', `<div class="pair-result">
  <button></button><div aria-live="polite"></div>
</div>`)
const [from, to] = pair.querySelectorAll('select')
const [input, output] = pair.querySelectorAll('.example-body')
const trigger = pair.querySelector('button')

function lines(pane, text) {
  pane.replaceChildren(...text.map(line => {
    const row = document.createElement('div')
    if (line.startsWith('−') || line.includes('exit 101')) row.className = 'removed'
    row.textContent = line
    return row
  }))
}

function transfer(root) {
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) return
  const wire = root.querySelector('.example-wire')
  const vertical = wire.clientHeight > wire.clientWidth
  const dot = document.createElement('i')
  wire.replaceChildren(dot)
  const travel = vertical ? 'translateY(' + wire.clientHeight + 'px)' : 'translateX(' + wire.clientWidth + 'px)'
  dot.animate([{ transform: 'none' }, { transform: travel }], 480).onfinish = () => dot.remove()
  const target = root.querySelector('.example-pane:last-child .example-body')
  for (const animation of target.getAnimations()) animation.cancel()
  target.animate([{ opacity: .6 }, { opacity: 1 }], { delay: 400, duration: 250, fill: 'backwards' })
}

function updatePair() {
  const sample = example(from.value, to.value)
  lines(input, sample.input)
  lines(output, sample.output)
  trigger.textContent = '↻ ' + sample.action
  const description = connections.get(from.value).get(to.value)
  pair.querySelector('.pair-result div').replaceChildren(...description.cloneNode(true).childNodes)
  transfer(pair)
}

for (const name of connections.keys()) from.add(new Option(name))
from.onchange = () => {
  to.replaceChildren()
  for (const name of connections.get(from.value).keys()) to.add(new Option(name))
  updatePair()
}
to.onchange = updatePair
trigger.onclick = () => transfer(pair)
from.onchange()

const widget = desktop('widget-demo', `
  ${bar()}
  <div class="example-wire" aria-hidden="true"></div>
  <div class="example-pane">
    <div class="sample-title">⠿ Runner</div>
    <div class="example-body"><strong>Auto-run on</strong><br>echo "Battery at $RATSPACE_PERCENT%"<br><b aria-live="polite"></b></div>
  </div>`)
widget.insertAdjacentHTML('beforeend', `<div class="sample-actions">
  <button>Connect battery</button><button disabled>Change charge</button>
</div>`)
const [battery, toggle, change] = widget.querySelectorAll('button')
const runner = widget.querySelector('.example-pane')
const log = runner.querySelector('b')
let percent = 72
function connect(on) {
  widget.classList.toggle('connected', on)
  toggle.textContent = on ? 'Disconnect' : 'Connect battery'
  change.disabled = !on
  log.textContent = on ? 'Waiting for a change…' : 'No input connected'
  if (on) transfer(widget)
}
connect(false)
toggle.onclick = () => connect(change.disabled)
battery.onclick = () => change.disabled ? connect(true) : change.click()
battery.draggable = true
battery.ondragstart = event => {
  event.dataTransfer.setData('text/plain', 'Battery')
  runner.classList.add('drop-target')
}
battery.ondragend = () => runner.classList.remove('drop-target')
runner.ondragover = event => {
  if (runner.classList.contains('drop-target')) event.preventDefault()
}
runner.ondrop = event => {
  if (!runner.classList.contains('drop-target')) return
  event.preventDefault()
  connect(true)
}
change.onclick = () => {
  percent = percent === 1 ? 100 : percent - 1
  battery.textContent = '▰ ' + percent + '%'
  transfer(widget)
  log.textContent = 'Battery at ' + percent + '%'
}
