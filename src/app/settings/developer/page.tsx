import Link from "next/link";
import DeveloperSettings from "@/components/developer-settings";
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
      <div>
        <Link className="action" href="/settings/" prefetch={false}>
          ← Back to Settings
        </Link>
      </div>
      <DeveloperSettings />
    </>
  );
}
