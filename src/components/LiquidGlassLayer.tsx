import React, { useEffect, useRef } from "react";
import type { TabId } from "../types";
import {
  LiquidGlassEngine,
  type GlassFrameData,
  type GlassSurfaceInput,
  type LensTargetInput,
} from "../utils/liquidGlassEngine";

interface LiquidGlassLayerProps {
  backdropUrl: string | null;
  activeTab: TabId;
  contentRef: React.RefObject<HTMLElement | null>;
}

function toGlSurface(
  rect: DOMRect,
  radiusCss: number,
  dpr: number,
  winH: number,
  scrollable: boolean
): GlassSurfaceInput | null {
  if (rect.width < 4 || rect.height < 4) return null;
  const cx = (rect.left + rect.width * 0.5) * dpr;
  const cy = (winH - (rect.top + rect.height * 0.5)) * dpr;
  return {
    cx,
    cy,
    halfW: rect.width * 0.5 * dpr,
    halfH: rect.height * 0.5 * dpr,
    radius: Math.min(radiusCss * dpr, rect.width * 0.5 * dpr, rect.height * 0.5 * dpr),
    scrollable,
  };
}

export const LiquidGlassLayer: React.FC<LiquidGlassLayerProps> = ({
  backdropUrl,
  activeTab,
  contentRef,
}) => {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const engineRef = useRef<LiquidGlassEngine | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;

    const collectFrameData = (): GlassFrameData => {
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const winH = window.innerHeight;
      const surfaces: GlassSurfaceInput[] = [];

      const pushEl = (el: Element | null, defaultRadius: number, scrollable: boolean) => {
        if (!el) return;
        const rect = el.getBoundingClientRect();
        const style = getComputedStyle(el);
        const parsed = parseFloat(style.borderTopLeftRadius);
        const radius = Number.isFinite(parsed) && parsed > 0 ? parsed : defaultRadius;
        const surface = toGlSurface(rect, radius, dpr, winH, scrollable);
        if (surface) surfaces.push(surface);
      };

      // Fixed HUD elements
      pushEl(document.querySelector(".tv-nav-pills"), 999, false);
      document.querySelectorAll(".tv-status-badge").forEach((el) => pushEl(el, 999, false));
      pushEl(document.querySelector(".shortcuts-modal"), 24, false);
      pushEl(document.querySelector(".tv-toast"), 16, false);

      // Scrollable content area bounds & panels
      const contentEl = contentRef.current;
      let contentYBounds: [number, number] = [0, winH * dpr];
      if (contentEl) {
        const cRect = contentEl.getBoundingClientRect();
        contentYBounds = [(winH - cRect.bottom) * dpr, (winH - cRect.top) * dpr];
        contentEl.querySelectorAll(".feature-toolbar, .tv-panel").forEach((el) => {
          const r = el.getBoundingClientRect();
          if (r.bottom > cRect.top - 24 && r.top < cRect.bottom + 24) {
            pushEl(el, 22, true);
          }
        });
      }

      // Active nav pill spring lens target
      let lensTarget: LensTargetInput | null = null;
      const activePill = document.querySelector(".tv-nav-pill.active");
      if (activePill) {
        const rect = activePill.getBoundingClientRect();
        if (rect.width >= 4 && rect.height >= 4) {
          lensTarget = {
            cx: (rect.left + rect.width * 0.5) * dpr,
            cy: (winH - (rect.top + rect.height * 0.5)) * dpr,
            halfW: rect.width * 0.5 * dpr,
            halfH: rect.height * 0.5 * dpr,
            radius: rect.height * 0.5 * dpr,
          };
        }
      }

      return { surfaces, lensTarget, contentYBounds };
    };

    const engine = new LiquidGlassEngine(canvas, collectFrameData);
    engine.setBackdrop(backdropUrl, activeTab);
    engineRef.current = engine;

    return () => {
      engine.destroy();
      engineRef.current = null;
    };
  }, [contentRef]);

  useEffect(() => {
    engineRef.current?.setBackdrop(backdropUrl, activeTab);
  }, [backdropUrl, activeTab]);

  return <canvas ref={canvasRef} className="liquid-glass-canvas" aria-hidden="true" />;
};
