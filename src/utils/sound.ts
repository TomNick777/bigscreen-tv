let audioCtx: AudioContext | null = null;

function getCtx(): AudioContext | null {
  if (typeof window === "undefined") return null;
  if (!audioCtx) {
    const Ctx = window.AudioContext || (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (Ctx) {
      audioCtx = new Ctx();
    }
  }
  if (audioCtx && audioCtx.state === "suspended") {
    audioCtx.resume().catch(() => {});
  }
  return audioCtx;
}

function playTone(freq: number, duration: number, gainPeak: number, type: OscillatorType = "sine") {
  const ctx = getCtx();
  if (!ctx) return;
  const now = ctx.currentTime;
  const osc = ctx.createOscillator();
  const gain = ctx.createGain();
  osc.type = type;
  osc.frequency.setValueAtTime(freq, now);
  gain.gain.setValueAtTime(0.0001, now);
  gain.gain.exponentialRampToValueAtTime(gainPeak, now + 0.01);
  gain.gain.exponentialRampToValueAtTime(0.0001, now + duration);
  osc.connect(gain);
  gain.connect(ctx.destination);
  osc.start(now);
  osc.stop(now + duration + 0.02);
}

export const tvSound = {
  nav(enabled: boolean) {
    if (enabled) playTone(520, 0.045, 0.04, "sine");
  },
  confirm(enabled: boolean) {
    if (!enabled) return;
    playTone(660, 0.07, 0.05, "triangle");
    setTimeout(() => playTone(880, 0.09, 0.045, "triangle"), 45);
  },
  back(enabled: boolean) {
    if (enabled) playTone(380, 0.06, 0.04, "sine");
  },
};
