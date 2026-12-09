"use client";
import { useEffect, useState } from "react";
export function TouchKeyboard() {
  const [field, set] = useState<HTMLInputElement>(),
    [shift, toggle] = useState(false),
    [symbols, switchTo] = useState(false);
  useEffect(() => {
    function focus(e: FocusEvent) {
      const input = e.target instanceof HTMLInputElement ? e.target : undefined;
      // Keep the layout stable while a button is pressed; Done dismisses it.
      if (!input) return;
      set(input);
      requestAnimationFrame(() => input.scrollIntoView({ block: "start" }));
    }
    document.addEventListener("focusin", focus);
    return () => document.removeEventListener("focusin", focus);
  }, []);
  if (!field) return null;
  function type(key: string) {
    if (!field) return;
    const start = field.selectionStart ?? field.value.length,
      end = field.selectionEnd ?? start;
    field.setRangeText(
      key === "⌫" ? "" : key,
      key === "⌫" && start === end ? Math.max(0, start - 1) : start,
      end,
      "end",
    );
    field.dispatchEvent(new Event("input", { bubbles: true }));
  }
  return (
    <div className="keyboard" onPointerDown={(e) => e.preventDefault()}>
      {(symbols
        ? ["1234567890", "!@#$%^&*()", "-_=+[]{}|\\", ":;'\"<>?/~\x60", ",."]
        : ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm.-"]
      ).map((row) => (
        <div key={row}>
          {[...(shift ? row.toUpperCase() : row)].map((key) => (
            <button key={key} onClick={() => type(key)}>
              {key}
            </button>
          ))}
        </div>
      ))}
      <div>
        <button onClick={() => toggle(!shift)}>Shift</button>
        <button onClick={() => switchTo(!symbols)}>
          {symbols ? "ABC" : "#+"}
        </button>
        <button onClick={() => type(" ")}>Space</button>
        <button onClick={() => type("⌫")}>⌫</button>
        <button
          onClick={() => {
            field.blur();
            set(undefined);
          }}
        >
          Done
        </button>
      </div>
    </div>
  );
}
