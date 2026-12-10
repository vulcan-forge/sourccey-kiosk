import Link from "next/link";
import { SoftwareUpdates } from "@/components/software-updates";
export default function Page() {
  return (
    <>
      <div className="page-heading">
        <small>MAINTENANCE</small>
        <h2>Kiosk Setup & Updates</h2>
        <p>Keep your kiosk and robot runtime ready for the next session.</p>
      </div>
      <div className="page-actions">
        <Link className="action" href="/settings/system/" prefetch={false}>
          ← Back to System
        </Link>
      </div>
      <SoftwareUpdates expanded />
    </>
  );
}
