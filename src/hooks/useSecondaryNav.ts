import { useLayoutEffect, useRef } from "react";

type Step = -1 | 1;

export function stepSecondaryNav(delta: Step) {
  const event = new CustomEvent<Step>("tv:secondary-navigation", { detail: delta, cancelable: true });
  return !window.dispatchEvent(event);
}

export function useSecondaryNav(count: number, current: number, select: (index: number) => void) {
  useLayoutEffect(() => {
    if (count < 2) return;
    const handleStep = (event: Event) => {
      event.preventDefault();
      const delta = (event as CustomEvent<Step>).detail;
      select((current + delta + count) % count);
    };
    window.addEventListener("tv:secondary-navigation", handleStep);
    return () => window.removeEventListener("tv:secondary-navigation", handleStep);
  }, [count, current, select]);
}

export function dispatchBackAction(): boolean {
  const event = new CustomEvent("tv:back-navigation", { cancelable: true });
  return !window.dispatchEvent(event);
}

export function useBackHandler(onBack: () => boolean | void) {
  const handlerRef = useRef(onBack);
  handlerRef.current = onBack;

  useLayoutEffect(() => {
    const handleBack = (event: Event) => {
      if (handlerRef.current() !== false) {
        event.preventDefault();
      }
    };
    window.addEventListener("tv:back-navigation", handleBack);
    return () => window.removeEventListener("tv:back-navigation", handleBack);
  }, []);
}
