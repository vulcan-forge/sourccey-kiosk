"use client";
import { useEffect, useState } from "react";
import { usePathname } from "next/navigation";
import { createPortal } from "react-dom";
export function TouchKeyboard() {
  return <Keyboard key={usePathname()} />;
}
function Keyboard() {
  const [field, set] = useState<HTMLInputElement>(),
    [shift, toggle] = useState(false),
    [symbols, switchTo] = useState(false);
  useEffect(() => {
    function focus(e: FocusEvent) {
      const input = e.target instanceof HTMLInputElement ? e.target : undefined;
      // Keep the layout stable while a button is pressed; Done dismisses it.
      if (
        !input ||
        input.selectionStart === null ||
        input.disabled ||
        input.readOnly
      )
        return;
      set(input);
      requestAnimationFrame(() => input.scrollIntoView({ block: "start" }));
    }
    const close = () => set(undefined);
    document.addEventListener("focusin", focus);
    window.addEventListener("sourccey:keyboard-close", close);
    return () => {
      document.removeEventListener("focusin", focus);
      window.removeEventListener("sourccey:keyboard-close", close);
    };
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
  const keyboard = (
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
  const dialog = field.closest("dialog");
  return dialog ? createPortal(keyboard, dialog) : keyboard;
}
