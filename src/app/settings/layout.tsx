import type { ReactNode } from "react";
import SettingsNav from "@/components/settings-nav";

export default function SettingsLayout({ children }: { children: ReactNode }) {
  return (
    <div className="settings-workspace">
      <SettingsNav />
      <div className="settings-content settings-page">{children}</div>
    </div>
  );
}
