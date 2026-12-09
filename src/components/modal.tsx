"use client";
import { useEffect, useId, useRef, type ReactNode } from "react";
import { Icon } from "./icon";
export function Modal({
  title,
  close,
  children,
}: {
  title: string;
  close: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null),
    id = useId();
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => {
      dialog.close();
      window.dispatchEvent(new Event("sourccey:keyboard-close"));
    };
  }, []);
  return (
    <dialog ref={ref} aria-labelledby={id} onCancel={close} className="modal">
      <div className="modal-heading">
        <h2 id={id}>{title}</h2>
        <button
          type="button"
          className="icon-button"
          aria-label="Close dialog"
          onClick={close}
        >
          <Icon name="close" />
        </button>
      </div>
      <div className="modal-body">{children}</div>
    </dialog>
  );
}
