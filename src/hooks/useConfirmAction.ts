import { useCallback, useEffect, useRef, useState } from "react";

export function useConfirmAction(onArm?: () => void) {
  const [confirmKey, setConfirmKey] = useState<string | null>(null);
  const timer = useRef<number | null>(null);

  const clearConfirm = useCallback(() => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
    setConfirmKey(null);
  }, []);

  const armConfirm = useCallback((key: string, action: () => void | Promise<void>) => {
    if (confirmKey === key) {
      clearConfirm();
      void action();
      return;
    }
    if (timer.current !== null) window.clearTimeout(timer.current);
    setConfirmKey(key);
    onArm?.();
    timer.current = window.setTimeout(() => {
      setConfirmKey(prev => (prev === key ? null : prev));
      timer.current = null;
    }, 5000);
  }, [clearConfirm, confirmKey, onArm]);

  useEffect(() => clearConfirm, [clearConfirm]);

  return { confirmKey, armConfirm, clearConfirm };
}
