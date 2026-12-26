document.querySelectorAll('[data-copy]').forEach((button) => {
  button.addEventListener('click', async () => {
    const code = document.getElementById(button.dataset.copy);
    if (!code) return;
    try {
      await navigator.clipboard.writeText(code.textContent.trim());
      const label = button.textContent;
      button.textContent = 'Copied ✓';
      document.getElementById('copy-status').textContent = 'Commands copied to clipboard.';
      setTimeout(() => { button.textContent = label; }, 2000);
    } catch {
      const range = document.createRange();
      range.selectNodeContents(code);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      document.getElementById('copy-status').textContent = 'Clipboard unavailable. Commands selected; use your copy shortcut.';
    }
  });
});

// The playground is the desktop interface plus SQLite, so it loads only on request.
const play = document.getElementById('play');
if (play) {
  play.addEventListener('click', () => {
    const frame = document.createElement('iframe');
    frame.src = 'play/';
    frame.title = 'Klyndb playground';
    play.textContent = 'Loading…';
    play.disabled = true;
    frame.addEventListener('load', () => {
      // Moving the frame would reload it, so everything else leaves instead.
      for (const node of [...frame.parentElement.children]) if (node !== frame) node.remove();
      frame.style.visibility = '';
      frame.focus();
    }, { once: true });
    frame.style.cssText = 'position:absolute;inset:0;visibility:hidden';
    document.getElementById('stage').append(frame);
  });
}
