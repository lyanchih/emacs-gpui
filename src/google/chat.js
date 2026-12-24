// Run only in the top-level AI search document. Never inspect account pages.
prompt => {
  const ai = location.origin === "https://www.google.com" &&
    (location.pathname === "/ai" || (location.pathname === "/search" &&
      new URLSearchParams(location.search).get("udm") === "50"));
  if (!ai) return JSON.stringify(prompt === null ? {blocks: []} : {error: "Open AI Mode in Browser first."});
  const panel = document.querySelector('.I6JwNc[role=main],main,[role=main]') || document.body;
  const visible = el => el.getClientRects().length && el.clientWidth && el.clientHeight &&
    !el.closest('[inert],[aria-hidden=true]') && getComputedStyle(el).visibility !== 'hidden';
  if (prompt !== null) {
    const field = [...panel.querySelectorAll('textarea,[contenteditable=true],input[name=q]')]
      .findLast(el => visible(el) && !el.disabled && !el.readOnly);
    if (!field) return JSON.stringify({error:"No editor. Check Browser or reload."});
    if (field.isContentEditable) {
      field.focus();
      getSelection().selectAllChildren(field);
      document.execCommand("insertText", false, prompt);
    } else {
      Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, prompt);
      field.dispatchEvent(new InputEvent("input", {bubbles:true, inputType:"insertText", data:prompt}));
    }
    if ((field.isContentEditable ? field.innerText : field.value).trim() !== prompt.trim())
      return JSON.stringify({error:"Editor did not accept text. Check Browser."});
    // Google may enable or mount Send on a later render.
    return (async () => {
      for (let attempt = 0; attempt < 12; attempt++) {
        if (!field.isConnected || (field.isContentEditable ? field.innerText : field.value).trim() !== prompt.trim()) break;
        const send = [...(field.closest(".AgWCw,form") || panel).querySelectorAll(
          'button.OEueve,button[aria-label="傳送"],button[aria-label="Send"],button[type=submit]')]
          .find(el => visible(el) && !el.disabled && el.getAttribute("aria-disabled") !== "true");
        if (send) {
          send.click();
          return JSON.stringify({sent:true});
        }
        await new Promise(resolve => setTimeout(resolve, 75));
      }
      return JSON.stringify({error:"Send unavailable. Check Browser."});
    })();
  }
  if (!window.__gpuiObserver) {
    window.__gpuiDirty = true;
    window.__gpuiObserver = new MutationObserver(() => window.__gpuiDirty = true);
    window.__gpuiObserver.observe(document.documentElement, {childList:true,subtree:true,characterData:true,attributes:true});
  }
  if (!window.__gpuiDirty) return "";
  window.__gpuiDirty = false;
  const blocks = [];
  const semantic = 'p,pre,li,blockquote,table,h1,h2,h3,h4,[role=heading],[data-user-query],[data-query]';
  function visit(el) {
    if (el.matches('nav,header,footer,form,button,[role=button],textarea,input,[contenteditable],script,style,.AgWCw,[aria-hidden=true]')) return;
    const children = [...el.children];
    if (el.matches(semantic) || !children.some(c => !['inline','inline-block'].includes(getComputedStyle(c).display))) {
      const text = visible(el) && el.innerText?.trim();
      if (text) blocks.push({text, question:el.matches('h1,[role=heading][aria-level="1"],[data-query],[data-user-query]')});
    } else {
      for (const child of el.childNodes) {
        if (child.nodeType === Node.ELEMENT_NODE) visit(child);
        else if (child.nodeType === Node.TEXT_NODE && child.textContent.trim() && visible(el))
          blocks.push({text:child.textContent.trim(), question:false});
      }
    }
  }
  visit(panel);
  return JSON.stringify({blocks});
}
