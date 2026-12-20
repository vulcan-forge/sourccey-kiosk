"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { Icon } from "./icon";

export default function SettingsNav() {
  const pathname = usePathname().replace(/\/$/, "");
  return (
    <aside className="settings-sidebar">
      <Link className="settings-back" href="/" prefetch={false}>
        <span aria-hidden="true">←</span> Back to Home
      </Link>
      <div className="settings-title">
        <Icon name="settings" />
        <h1>Settings</h1>
      </div>
      <p className="settings-caption">Make Sourccey yours</p>
      <nav aria-label="Settings categories">
        {(
          [
            ["/settings/", "General", "robot", "Account & pairing"],
            ["/settings/power/", "Battery & Power", "battery", "Touch to wake"],
            ["/settings/network/", "Network", "network", "Wi-Fi & connections"],
            ["/settings/audio/", "Audio", "speaker", "Microphone & speakers"],
            ["/settings/qa/", "QA", "check", "Robot motion tests"],
            ["/settings/system/", "System", "chip", "Updates & advanced"],
          ] as const
        ).map(([href, title, icon, subtitle]) => {
          const selected =
            pathname === href.replace(/\/$/, "") ||
            (title === "System" &&
              ["/settings/developer", "/settings/logs", "/setup"].includes(
                pathname,
              ));
          return (
            <Link
              key={href}
              href={href}
              prefetch={false}
              aria-current={selected ? "page" : undefined}
            >
              <span
                className={`settings-category-icon category-${icon === "battery" ? "power" : title.toLowerCase()}`}
              >
                <Icon name={icon} />
              </span>
              <span>
                {title}
                <small>{subtitle}</small>
              </span>
              <Icon className="settings-category-arrow" name="arrow" />
            </Link>
          );
        })}
      </nav>
      <p className="settings-local-note">
        <span className="connection-dot" /> Local robot settings
      </p>
    </aside>
  );
}
