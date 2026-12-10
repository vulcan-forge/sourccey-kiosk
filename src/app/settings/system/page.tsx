import Link from "next/link";
import { Icon } from "@/components/icon";

export default function Page() {
  return (
    <>
      <div className="page-heading">
        <small>MAINTENANCE</small>
        <h2>System</h2>
        <p>Software updates, diagnostics and advanced configuration.</p>
      </div>
      <section className="settings-menu box" aria-label="System settings">
        {(
          [
            [
              "/setup/",
              "Kiosk Updates",
              "Update the kiosk or repair the robot runtime.",
              "refresh",
              "Open Kiosk Update",
            ],
            [
              "/settings/logs/",
              "Logs",
              "Review local app and robot service logs.",
              "logs",
              "Open Logs",
            ],
            [
              "/settings/developer/",
              "Developer Settings",
              "Cloud environments, endpoints and robot maintenance.",
              "tools",
              "Open Developer Settings",
            ],
          ] as const
        ).map(([href, title, description, icon, label]) => (
          <Link href={href} key={href} prefetch={false} aria-label={label}>
            <span className="settings-category-icon">
              <Icon name={icon} />
            </span>
            <span>
              <strong>{title}</strong>
              <small>{description}</small>
            </span>
            <Icon name="arrow" />
          </Link>
        ))}
      </section>
    </>
  );
}
