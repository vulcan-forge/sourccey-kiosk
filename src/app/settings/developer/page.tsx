import Link from "next/link";
import DeveloperSettings from "@/components/developer-settings";
import RobotMaintenance from "@/components/robot-maintenance";
import Controls from "@/components/controls";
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
        <Link className="action" href="/settings/" prefetch={false}>
          ← Back to Settings
        </Link>
      </div>
      <DeveloperSettings />
      <section className="box">
        <h2>Touchscreen controls</h2>
        <Controls manual />
      </section>
      <RobotMaintenance />
    </>
  );
}
