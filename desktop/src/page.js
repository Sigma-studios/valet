// valet-desktop: in each of valet's pages, what a browser would do around them.
(() => {
  const tell = (key) => window.ipc.postMessage(JSON.stringify({ key }));
  // A form for a new tab (Log in to Microsoft) is sent from the window itself:
  // valet answers it by sending on to the provider, which opens in the browser.
  document.addEventListener('submit', (e) => {
    if (e.target instanceof HTMLFormElement && e.target.target === '_blank') e.target.removeAttribute('target');
  }, true);
  document.addEventListener('keydown', (e) => {
    const ctrl = e.ctrlKey && !e.altKey && !e.metaKey;
    if (ctrl && !e.shiftKey && e.key === 'q') tell('quit');
    else if (ctrl && !e.shiftKey && e.key === 'w') tell('hide');
    else if (ctrl && (e.key === '+' || e.key === '=')) tell('zoom-in');
    else if (ctrl && e.key === '-') tell('zoom-out');
    else if (ctrl && e.key === '0') tell('zoom-reset');
    else if (e.key === 'F5' || (ctrl && e.key === 'r')) location.reload();
    else if (e.altKey && e.key === 'ArrowLeft') history.back();
    else if (e.altKey && e.key === 'ArrowRight') history.forward();
    else return;
    e.preventDefault();
  }, true);
  // The mouse's back and forward buttons.
  document.addEventListener('mouseup', (e) => {
    if (e.button === 3) history.back();
    else if (e.button === 4) history.forward();
  });
})();
