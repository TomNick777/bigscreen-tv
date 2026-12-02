import { useEffect, useRef } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { isTauriEnv } from "../api/tauri";
import type { TvAction } from "../types";

export function useTvInput(onAction: (action: TvAction) => void, keyboardEnabled = true) {
  const handlerRef = useRef(onAction);
  handlerRef.current = onAction;
  const keyboardEnabledRef = useRef(keyboardEnabled);
  keyboardEnabledRef.current = keyboardEnabled;

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!keyboardEnabledRef.current) return;
      const target = e.target as HTMLElement | null;
      const tag = target?.tagName;
      const isTyping =
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        tag === "SELECT" ||
        Boolean(target?.isContentEditable);

      if (isTyping) {
        if (e.key === "Escape") {
          e.preventDefault();
          target?.blur();
        }
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        handlerRef.current("search");
        return;
      }
      if (e.altKey && e.key === "ArrowLeft") {
        e.preventDefault();
        handlerRef.current("back");
        return;
      }
      if (e.ctrlKey || e.altKey || e.metaKey) {
        return;
      }

      const map: Record<string, TvAction> = {
        ArrowUp: "up",
        w: "up",
        W: "up",
        ArrowDown: "down",
        s: "down",
        S: "down",
        ArrowLeft: "left",
        a: "left",
        A: "left",
        ArrowRight: "right",
        d: "right",
        D: "right",
        Enter: "confirm",
        " ": "confirm",
        Escape: "back",
        Backspace: "back",
        q: "tab_prev",
        Q: "tab_prev",
        e: "tab_next",
        E: "tab_next",
        "1": "tab_1",
        "2": "tab_2",
        "3": "tab_3",
        "4": "tab_4",
        "5": "tab_5",
        "6": "tab_6",
        "[": "section_prev",
        "]": "section_next",
        "/": "search",
        F1: "menu",
        m: "menu",
        M: "menu",
        "?": "help",
      };
      const act = map[e.key];
      if (act) {
        e.preventDefault();
        handlerRef.current(act);
      }
    };

    const onMouseUp = (e: MouseEvent) => {
      if (!keyboardEnabledRef.current) return;
      if (e.button === 3) {
        e.preventDefault();
        handlerRef.current("back");
      }
    };

    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("mouseup", onMouseUp);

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
      window.removeEventListener("mouseup", onMouseUp);
      unlisten?.();
    };
  }, []);
}
