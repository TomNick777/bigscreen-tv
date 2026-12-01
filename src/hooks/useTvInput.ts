import { useEffect, useRef } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { isTauriEnv } from "../api/tauri";
import type { TvAction } from "../types";

export function useTvInput(onAction: (action: TvAction) => void) {
  const handlerRef = useRef(onAction);
  handlerRef.current = onAction;

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement)?.tagName;
      const isTyping = tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
      if (isTyping && e.key !== "Escape") {
        return;
      }

      const map: Record<string, TvAction> = {
        ArrowUp: "up",
        ArrowDown: "down",
        ArrowLeft: "left",
        ArrowRight: "right",
        Enter: "confirm",
        Escape: "back",
        Backspace: "back",
        q: "tab_prev",
        Q: "tab_prev",
        e: "tab_next",
        E: "tab_next",
        "[": "section_prev",
        "]": "section_next",
        "/": "search",
        F1: "menu",
      };
      const act = map[e.key];
      if (act) {
        e.preventDefault();
        handlerRef.current(act);
      }
    };

    window.addEventListener("keydown", onKeyDown);

    let disposed = false;
    let unlisten: (() => void) | undefined;
    if (isTauriEnv()) {
      getCurrentWebviewWindow().listen<TvAction>("gamepad:action", (event) => {
        if (!disposed) handlerRef.current(event.payload);
      }).then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      }).catch((error) => {
        console.error("Could not listen for gamepad input", error);
      });
    }

    return () => {
      disposed = true;
      window.removeEventListener("keydown", onKeyDown);
      unlisten?.();
    };
  }, []);
}
