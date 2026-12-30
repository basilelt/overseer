export const SILENCE_STEPS = [30, 60, 120, 300];

export function silenceWait(step: number, activityAt: number, now: number): number {
  return Math.max(0, activityAt + SILENCE_STEPS[step] * 1000 - now);
}

export function armSilence(activityAt: number, now: () => number, onSilent: (secs: number) => void): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let step = 0;
  const arm = () => {
    timer = setTimeout(() => {
      onSilent(SILENCE_STEPS[step]);
      if (step < SILENCE_STEPS.length - 1) {
        step++;
        arm();
      }
    }, silenceWait(step, activityAt, now()));
  };
  arm();
  return () => clearTimeout(timer);
}
