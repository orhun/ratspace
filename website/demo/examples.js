// Share the same starfield and pane chrome as the Ratatui component demos.
export function desktop(id, content) {
  const root = document.getElementById(id)
  root.className = 'live-example'
  root.innerHTML = `<div class="sample-desktop">
    <svg viewBox="0 0 900 540" preserveAspectRatio="xMidYMid slice" aria-hidden="true">
      <use href="../architecture/desktop.svg#skyline"/>
    </svg>
    ${content}
  </div>`
  return root
}

export function bar(interactive = false) {
  const tabs = ['1 ▥', '2 ▤', '3 ▣'].map((tab, i) => interactive
    ? `<button aria-label="Show tab ${i + 1}" aria-pressed="${i === 0}">${tab}</button>`
    : `<span>${tab}</span>`)
  return `<div class="example-bar">
    <span class="example-session">orbit <span>│</span> <b>cargo test</b></span>
    <div class="example-tabs">${tabs.join('')}</div>
    <span class="stats">CPU 18% │ 7.4G │ </span>
    <button class="charge">▰ 72%</button>
    <span class="example-clock">14:32:05</span>
  </div>`
}
