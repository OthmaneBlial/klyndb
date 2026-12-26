// Stands in for @tauri-apps/api/window: a browser tab has nothing to intercept.
export const getCurrentWindow = () => ({
  onCloseRequested: async () => () => {},
  destroy: async () => {},
});
