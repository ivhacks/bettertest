// The boss puts this first in Playwright's trace viewer, which a task's page frames from the
// artifacts' origin, where the page cannot look. It lays the viewer out as tall as what it shows,
// tells the page that height for the frame, so only the page scrolls, and keeps the viewer from
// scrolling the page: dragging the timeline brought the selected action into view, page and all.
(() => {
  Element.prototype.scrollIntoView = Element.prototype.scrollIntoViewIfNeeded = () => {};
  const focus = HTMLElement.prototype.focus;
  HTMLElement.prototype.focus = function (options) {
    focus.call(this, { ...options, preventScroll: true });
  };
  // Where Tab goes from `from` in `doc`, backwards with Shift: the first focusable element after it
  // in the document, as the browser would pick, or none past the last.
  const tabStop = (doc, from, back) => {
    const all = doc.querySelectorAll("a[href], button, input, select, textarea, [tabindex]");
    const stops = [...all].filter((s) => s.tabIndex >= 0 && !s.disabled && s.checkVisibility());
    const side = back ? Node.DOCUMENT_POSITION_PRECEDING : Node.DOCUMENT_POSITION_FOLLOWING;
    const beyond = stops.filter((s) => from.compareDocumentPosition(s) & side);
    return back ? beyond.at(-1) : beyond[0];
  };
  // The viewer never scrolls, so a key that scrolls would scroll the page: End in the actions, or
  // PageDown in a snapshot. Tab still moves focus, but without bringing it into view; past a
  // snapshot's last stop to the viewer's next, and past the viewer's last out of the frame, the
  // browser's way.
  const keepKeys = (win) =>
    win.addEventListener("keydown", (e) => {
      const typing = e.target.closest("input, textarea, select, [contenteditable]");
      const presses = e.key === " " && e.target.closest("button");
      const scrolls = /^(PageUp|PageDown|Home|End|ArrowUp|ArrowDown| )$/.test(e.key);
      if (scrolls && !typing && !presses) e.preventDefault();
      if (e.key !== "Tab" || e.defaultPrevented) return;
      const snapshot = win.frameElement;
      const next =
        tabStop(win.document, win.document.activeElement, e.shiftKey) ??
        (snapshot && tabStop(document, snapshot, e.shiftKey));
      if (next) {
        e.preventDefault();
        next.focus({ preventScroll: true });
      }
    });
  keepKeys(window);
  // A snapshot shows what its page's viewport did, and the wheel over it scrolls the page.
  const snapshotLoaded = (e) => {
    if (e.target.tagName !== "IFRAME") return;
    keepKeys(e.target.contentWindow);
    e.target.contentDocument.documentElement.style.setProperty("overflow", "hidden", "important");
  };
  document.addEventListener("load", snapshotLoaded, true);
  // Every pane as tall as what it holds, so none scrolls, and the actions down the left beside the
  // snapshot and the details under it, one line each, rather than stretching the snapshot's pane.
  // The bars lose their padding, and the snapshot its fake browser window.
  const actions = ".workbench > .vertical > .split-view-main > .horizontal";
  const style = document.createElement("style");
  style.textContent = `
    html, body, #root { height: auto }
    .workbench-loader { contain: none }
    .workbench > .vertical { display: grid; grid: auto 1fr / var(--sidebar-width) minmax(0, 1fr) }
    .workbench > .vertical > .split-view-main, ${actions} { display: contents }
    ${actions} > .split-view-sidebar { grid-area: 1 / 1 / 3 }
    ${actions} > .split-view-main { grid-area: 1 / 2 }
    .workbench > .vertical > .split-view-sidebar { grid-area: 2 / 2 }
    .workbench > .vertical .split-view-resizer { display: none }
    .workbench-loader-header .logo, .workbench-loader-header .product { display: none }
    .workbench-loader .workbench-loader-header { flex-basis: 24px; line-height: 24px }
    .workbench-loader .workbench-loader-header .toolbar-button { margin: 0 }
    .timeline-view { padding-top: 12px; overflow-x: clip }
    .action-title { flex-direction: row; align-items: center }
    .action-title > .hbox { display: contents }
    .action-title-subtitle { order: 1; flex: 1 1 0; margin: 0 0 0 6px }
    .action-title > .hbox > :not(.action-title-method) { order: 2 }
    .action-title .spacer { display: none }
    .action-title .action-duration { margin-left: auto }
    .snapshot-tab > .vbox { overflow: hidden }
    .snapshot-wrapper { flex: none; margin: 0 -10px -10px }
  `;
  // The viewer centres the snapshot, scaled to fit, in whatever its pane gives it; the pane takes
  // the snapshot's own height at its width instead, past the padding and the window's title bar
  // the viewer draws around it (40px, before scaling).
  const fitSnapshot = () => {
    const shown = document.querySelector(".snapshot-container");
    if (!shown) return;
    const pane = shown.parentElement;
    const scale = Math.min(pane.parentElement.clientWidth / parseFloat(shown.style.width), 1);
    const height = parseFloat(shown.style.height) * scale;
    // Only a change: setting the same again is a mutation too, which would measure again.
    const top = `${-10 - 40 * scale}px`;
    if (pane.style.marginTop !== top) pane.style.marginTop = top;
    if (pane.style.height !== `${height + 20}px`) pane.style.height = `${height + 20}px`;
  };
  let queued = false;
  let posted = 0;
  const measure = () => {
    queued = false;
    fitSnapshot();
    const height = Math.ceil(document.body.getBoundingClientRect().height);
    if (height !== posted) parent.postMessage(height, "*");
    posted = height;
  };
  const queue = () => {
    if (!queued) requestAnimationFrame(measure);
    queued = true;
  };
  addEventListener("resize", queue);
  addEventListener("DOMContentLoaded", () => {
    // After the viewer's own stylesheets, which this overrides.
    document.head.append(style);
    new MutationObserver(queue).observe(document.body, {
      subtree: true,
      childList: true,
      characterData: true,
      attributes: true,
    });
    queue();
  });
})();
