export const defaultMinutes = 3;
export const delays = [1, 3, 5, 10, 15, 30, 60, 120, 240, 0];
const key = "sourccey.display.idleMinutes";
const changed = "sourccey:idle-delay";

export function readDelay() {
  try {
    const stored = localStorage.getItem(key);
    return (
      delays.find((minutes) => String(minutes) === stored) ?? defaultMinutes
    );
  } catch {
    return defaultMinutes;
  }
}

export function saveDelay(minutes: number) {
  if (!delays.includes(minutes)) throw Error("Invalid idle timeout");
  localStorage.setItem(key, String(minutes));
  window.dispatchEvent(new Event(changed));
}

export function subscribeDelay(listener: () => void) {
  window.addEventListener(changed, listener);
  return () => window.removeEventListener(changed, listener);
}
