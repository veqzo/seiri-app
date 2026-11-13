import { invoke, isTauri } from "@tauri-apps/api/core";
import { useEffect, useRef } from "react";

export type TrayTarget = { kind: "profile"; name: string } | { kind: "doctor" };

/**
 * The native tray stores one navigation target. The window asks for it once at start
 * and whenever it gains focus or becomes visible; there is no timer (docs/p1-tray.md).
 */
export function useTrayNavigation(onTarget: (target: TrayTarget) => void) {
  const handler = useRef(onTarget);
  useEffect(() => {
    handler.current = onTarget;
  });
  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    function take() {
      invoke<TrayTarget | null>("take_tray_navigation")
        .then((target) => {
          if (active && target) handler.current(target);
        })
        // No tray target is a convenience only; the window stays usable without it.
        .catch(() => undefined);
    }
    function visible() {
      if (document.visibilityState === "visible") take();
    }
    take();
    window.addEventListener("focus", take);
    document.addEventListener("visibilitychange", visible);
    return () => {
      active = false;
      window.removeEventListener("focus", take);
      document.removeEventListener("visibilitychange", visible);
    };
  }, []);
}
