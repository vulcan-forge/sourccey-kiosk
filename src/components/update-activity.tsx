"use client";
import { Icon } from "./icon";
import Link from "next/link";
import { createContext, useContext, useEffect, type ReactNode } from "react";
import { usePathname } from "next/navigation";
import { useUpdateStatus } from "./use-update-status";
import { busyStates, stageLabels, stableUpdate } from "./update-state";

const UpdateNotice = createContext("");

export function HomeUpdateLink() {
  const notice = useContext(UpdateNotice);
  if (!notice) return null;
  return (
    <Link href="/setup/" prefetch={false} className="home-update">
      {notice}
      <Icon name="arrow" width={14} height={14} />
    </Link>
  );
}

export function UpdateActivity({ children }: { children: ReactNode }) {
  const { status, error } = useUpdateStatus(true, 2000);
  const notice =
    error || status.development || !status.configured
      ? ""
      : status.hardware_warning
        ? "Check hardware"
        : stableUpdate(status)
          ? "Update ready"
          : "";
  const pathname = usePathname();
  const working = busyStates.has(status.state);
  useEffect(() => {
    document.documentElement.dataset.updateActive = String(working);
    return () => {
      delete document.documentElement.dataset.updateActive;
    };
  }, [working]);
  return (
    <UpdateNotice value={notice}>
      {children}
      {status.development && (
        <span
          className="development-indicator"
          role="status"
          aria-label="Development mode"
        >
          Dev preview
        </span>
      )}
      {working && !pathname.startsWith("/setup") && (
        <Link className="update-activity" href="/setup/" prefetch={false}>
          <span className="update-spinner" aria-hidden="true" />
          <span>
            <strong>{stageLabels[status.state] || "Updating kiosk"}</strong>
            <small>View update progress →</small>
          </span>
        </Link>
      )}
    </UpdateNotice>
  );
}
