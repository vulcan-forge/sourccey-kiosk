import Link from "next/link";
import DeveloperSettings from "@/components/developer-settings";
import RobotMaintenance from "@/components/robot-maintenance";
export default function Page() {
  return (
    <>
      <div className="page-heading">
        <small>Kiosk Settings</small>
        <h1>Developer Settings</h1>
        <p>
          Switch between production, staging and custom Vulcan environments.
        </p>
      </div>
      <div className="page-actions">
        <Link className="action" href="/settings/system/" prefetch={false}>
          ← Back to System
        </Link>
      </div>
      <DeveloperSettings />
      <RobotMaintenance />
    </>
  );
}
