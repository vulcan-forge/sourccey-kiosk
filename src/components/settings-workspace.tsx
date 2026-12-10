import type { ReactNode } from "react";
import SettingsNav from "./settings-nav";

export default function SettingsWorkspace({
  children,
}: {
  children: ReactNode;
}) {
  return (
    <div className="settings-workspace">
      <SettingsNav />
      <div className="settings-content settings-page">{children}</div>
    </div>
  );
}
