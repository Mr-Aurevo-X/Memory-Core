// Frugality: the engine pauses when its window is hidden or minimized.
// The binary emits `mem://visibility` ({ label, visible }) on every change; on load,
// the page reads its window state (a window created hidden must not animate).
export async function pauseWhenHidden(engine) {
  const T = window.__TAURI__;
  const win = T?.window?.getCurrentWindow?.();
  if (!win) return;
  let heard = false;
  const apply = (visible) => engine.setFps(visible ? 'auto' : 'paused');
  await T.event.listen('mem://visibility', (e) => {
    if (e.payload?.label !== win.label) return;
    heard = true;
    apply(!!e.payload.visible);
  });
  try {
    const visible = (await win.isVisible()) && !(await win.isMinimized());
    if (!heard) apply(visible);
  } catch (_) { /* unknown state: leave the engine as is */ }
}
