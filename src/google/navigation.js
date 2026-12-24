// Operate on the live page without exporting its text or credentials.
key => {
  if (location.hostname !== "www.google.com") return;
  const visible = el => el.getClientRects().length && getComputedStyle(el).visibility !== "hidden";
  const all = (root, selector) => Array.from(root.querySelectorAll(selector)).filter(visible);
  if (key === "focus" || typeof key === "object") {
    const editor = 'textarea, [contenteditable=true], input[name=q]';
    const usable = el => !el.disabled && !el.readOnly && el.clientWidth && el.clientHeight &&
      !el.closest('[inert], [aria-hidden=true]') && el.checkVisibility({opacityProperty: true});
    const panel = document.querySelector('[role=main], main');
    const field = (panel && all(panel, editor).findLast(usable)) ||
      all(document, editor).findLast(usable);
    if (!field) return;
    if (key === "focus") {
      if (field !== document.activeElement) field.focus();
      return;
    }
    // Only handle keys Emacs received instead of WebKit. Never target the
    // account page, arbitrary active elements or a background tab.
    if (location.origin !== "https://www.google.com" ||
        new URLSearchParams(location.search).get("udm") !== "50" ||
        !field.matches("textarea,[contenteditable=true]")) return;
    if (field !== document.activeElement) field.focus();
    switch (key.action) {
      case "insert": document.execCommand("insertText", false, key.text); break;
      case "backspace": document.execCommand("delete"); break;
      case "delete": document.execCommand("forwardDelete"); break;
      case "select": field.select?.(); break;
      case "left": case "right": case "home": case "end":
        if (field.setSelectionRange) {
          const at = key.action === "home" ? 0 : key.action === "end" ? field.value.length :
            key.action === "left" ? Math.max(0, field.selectionStart - 1) : field.selectionEnd + 1;
          field.setSelectionRange(at, at);
        }
        break;
      case "submit":
        all(field.closest(".AgWCw") || panel || document,
          'button.OEueve,button[aria-label="傳送"],button[aria-label="Send"]')
          .find(usable)?.click();
        break;
    }
    return;
  }
  if (key === "read") {
    document.activeElement?.blur();
    return;
  }
  const root = document.querySelector('#rso, main, [role=main]') || document.body;
  const selection = getSelection();
  if (key === "copy" && !selection.isCollapsed) return;
  const mark = "data-gpui-current";
  const old = document.querySelector('[' + mark + ']');
  const headings = all(root, '[data-query], [data-user-query], [data-turn-id], h1, [role=heading][aria-level="1"]');
  const starts = headings.filter(el => !headings.some(other => other !== el && other.contains(el)));
  const blocks = all(root, 'p,pre,li,blockquote,table,h1,h2,h3,h4,[role=heading],div,span')
    .filter(el => !el.closest('button,nav,form,header,footer,[role=button],[contenteditable]') &&
      (el.matches('p,pre,li,blockquote,table,h1,h2,h3,h4,[role=heading]') ||
       Array.from(el.childNodes).some(n => n.nodeType === 3 && n.textContent.trim())))
    .filter(el => !el.parentElement?.closest('p,pre,li,blockquote,table,h1,h2,h3,h4,[role=heading]'));
  if (!blocks.length) return;
  const boundaries = starts.length ? starts : blocks.filter(el => el.matches('h2,[role=heading]'));
  const turns = [...new Set(boundaries.map(el => blocks.findIndex(b => el.contains(b) ||
    (el.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING))).filter(i => i >= 0))];
  if (!turns.length || turns[0] !== 0) turns.unshift(0);
  let i = blocks.indexOf(old);
  if (i < 0) i = Math.max(0, blocks.findIndex(b => b.getBoundingClientRect().bottom > 64));
  const t = turns.findLastIndex(start => start <= i);
  const last = turns[t+1] ?? blocks.length;
  switch (key) {
    case "next-turn": i = turns[t+1] ?? turns[t]; break;
    case "prev-turn": i = turns[Math.max(0,t-1)]; break;
    case "down": i = Math.min(last-1,i+1); break;
    case "up": i = Math.max(turns[t],i-1); break;
    case "home": i = 0; break;
    case "end": i = blocks.length-1; break;
    case "next": case "prev": {
      let container = blocks[i].parentElement;
      while (container && !(container.scrollHeight > container.clientHeight &&
             /auto|scroll/.test(getComputedStyle(container).overflowY))) container = container.parentElement;
      (container || window).scrollBy(0, (key === "next" ? 1 : -1) * innerHeight * .8);
      old?.removeAttribute(mark);
      return;
    }
    case "copy": selection.selectAllChildren(blocks[i]); return;
    default: return;
  }
  if (!document.getElementById('gpui-reader-style')) {
    const style = document.createElement("style");
    style.id = "gpui-reader-style";
    style.textContent = "[data-gpui-current]{outline:2px solid #129b91!important;outline-offset:3px}";
    document.head.append(style);
  }
  selection.removeAllRanges();
  old?.removeAttribute(mark);
  blocks[i].setAttribute(mark,"");
  blocks[i].scrollIntoView({block:"center"});
}
