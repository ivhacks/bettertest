// The boss puts this first in Playwright's trace viewer, which a task's page frames from the
// artifacts' origin, where the page cannot look. It tells the page how tall the frame has to be
// for none of the viewer's panes to scroll, so only the page scrolls, and keeps the viewer from
// scrolling the page: dragging the timeline brought the selected action into view, page and all.
(() => {
  Element.prototype.scrollIntoView = Element.prototype.scrollIntoViewIfNeeded = () => {};
  const focus = HTMLElement.prototype.focus;
  HTMLElement.prototype.focus = function (options) {
    focus.call(this, { ...options, preventScroll: true });
  };
  // The viewer never scrolls, so a key that scrolls would scroll the page: End in the actions, or
  // PageDown in a snapshot.
  const keepKeys = (win) =>
    win.addEventListener("keydown", (e) => {
      const typing = e.target.closest("input, textarea, select, button, [contenteditable]");
      const scrolls = /^(PageUp|PageDown|Home|End|ArrowUp|ArrowDown| )$/.test(e.key);
      if (scrolls && !typing) e.preventDefault();
    });
  keepKeys(window);
  const snapshotLoaded = (e) => e.target.tagName === "IFRAME" && keepKeys(e.target.contentWindow);
  document.addEventListener("load", snapshotLoaded, true);
  // The details under the actions keep a fixed height, which no taller frame changes: their own.
  const style = document.createElement("style");
  style.textContent = ".split-view.vertical > .split-view-sidebar { flex-basis: auto !important }";
  document.head.append(style);
  let queued = false;
  const measure = () => {
    queued = false;
    let over = 0;
    // Not a code editor's textarea, which takes typing and scrolls by itself however tall the
    // frame: the Locator tab's grew the frame without end.
    for (const e of document.body.querySelectorAll(":not(textarea)")) {
      const more = e.scrollHeight - e.clientHeight;
      if (more > over && /auto|scroll/.test(getComputedStyle(e).overflowY)) over = more;
    }
    // A pane shares what the frame grows by with others, so this goes on until none scrolls.
    if (over > 1 && innerHeight < 50000) parent.postMessage(innerHeight + over, "*");
  };
  const queue = () => {
    if (!queued) requestAnimationFrame(measure);
    queued = true;
  };
  addEventListener("resize", queue);
  addEventListener("DOMContentLoaded", () => {
    new MutationObserver(queue).observe(document.body, {
      subtree: true,
      childList: true,
      characterData: true,
      attributes: true,
    });
    queue();
  });
})();
