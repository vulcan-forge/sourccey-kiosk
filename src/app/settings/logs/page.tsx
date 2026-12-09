import Link from "next/link";
import ServiceLogs from "@/components/service-logs";
export default function Page() {
  return (
    <>
      <div className="page-heading">
        <small>Kiosk Settings</small>
        <h1>Logs</h1>
        <p>Review local log files captured on the robot.</p>
      </div>
      <div>
        <Link className="action" href="/settings/" prefetch={false}>
          ← Back to Settings
        </Link>
      </div>
      <ServiceLogs />
    </>
  );
}
