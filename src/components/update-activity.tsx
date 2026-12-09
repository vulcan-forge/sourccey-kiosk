"use client";
import Link from "next/link";
import { useEffect } from "react";
import { usePathname } from "next/navigation";
import { useUpdateStatus } from "./use-update-status";
import { busyStates, stageLabels } from "./update-state";
export function UpdateActivity() {
  const { status } = useUpdateStatus(true, 2000);
  const pathname = usePathname();
  const working = busyStates.has(status.state);
  useEffect(() => {
    document.documentElement.dataset.updateActive = String(working);
    return () => {
      delete document.documentElement.dataset.updateActive;
    };
  }, [working]);
  return (
    <>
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
    </>
  );
}
