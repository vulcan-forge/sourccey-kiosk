import Link from "next/link";
import { SoftwareUpdates } from "@/components/software-updates";
export default function Page() {
  return (
    <div className="settings-page">
      <div className="page-heading">
        <h1>Kiosk Setup & Updates</h1>
        <p>Keep your kiosk and robot runtime ready for the next session.</p>
      </div>
      <div className="page-actions">
        <Link className="action" href="/settings/" prefetch={false}>
          ← Back to Settings
        </Link>
      </div>
      <SoftwareUpdates expanded />
    </div>
  );
}
