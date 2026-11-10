(() => {
  const localOrigin =
    (location.protocol === "tauri:" && location.hostname === "localhost") ||
    (["http:", "https:"].includes(location.protocol) &&
      location.hostname === "tauri.localhost");
  if (window.top !== window || !localOrigin || location.pathname !== "/")
    return;

  let pending = false;
  let finished = false;
  const visible = (element) => {
    for (let node = element; node; node = node.parentElement) {
      const style = getComputedStyle(node);
      if (
        node.inert ||
        style.display === "none" ||
        ["hidden", "collapse"].includes(style.visibility) ||
        style.contentVisibility === "hidden" ||
        Number(style.opacity) === 0
      )
        return false;
    }
    const rect = element.getBoundingClientRect();
    return (
      rect.width > 0 &&
      rect.height > 0 &&
      rect.bottom > 0 &&
      rect.right > 0 &&
      rect.top < innerHeight &&
      rect.left < innerWidth
    );
  };
  const interactive = () => {
    const buttons = [
      ...document.querySelectorAll(
        'main [role="group"][aria-label="Appearance"] button',
      ),
    ];
    return (
      document.visibilityState === "visible" &&
      buttons.length === 3 &&
      buttons.every((button) => !button.disabled && visible(button))
    );
  };
  const observer = new MutationObserver(() => {
    void check();
  });

  async function check() {
    if (pending || finished || !interactive()) return;
    pending = true;
    await document.fonts.ready;
    await new Promise((resolve) =>
      requestAnimationFrame(() => requestAnimationFrame(resolve)),
    );
    pending = false;
    if (!interactive()) return;
    finished = true;
    observer.disconnect();
    document.removeEventListener("visibilitychange", check);
    location.replace(new URL("/__seiri_startup_ready", location.href).href);
  }

  observer.observe(document, {
    childList: true,
    subtree: true,
    attributes: true,
  });
  document.addEventListener("visibilitychange", check);
  void check();
})();
