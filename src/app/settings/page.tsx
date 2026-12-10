import Link from "next/link";
import Settings from "@/components/settings";
import { Icon } from "@/components/icon";
import { Pairing } from "@/components/station";
export default function Page() {
  return (
    <>
      <div className="page-heading">
        <h1>Kiosk Settings</h1>
        <p>Manage your robot&apos;s configuration and credentials</p>
      </div>
      <Settings />
      <Pairing />
      <div className="settings-links">
        {(
          [
            [
              "/settings/developer/",
              "Developer Settings",
              "Switch cloud environments and configure local endpoints.",
              "settings",
              "Open Developer Settings",
            ],
            [
              "/settings/logs/",
              "Logs",
              "Review local app and robot service logs.",
              "logs",
              "Open Logs",
            ],
            [
              "/setup/",
              "Kiosk Updates",
              "Update the kiosk app or repair its robot runtime.",
              "refresh",
              "Open Kiosk Update",
            ],
          ] as const
        ).map(([href, title, description, icon, label]) => (
          <section className="box" key={href}>
            <h2 className="icon-heading">
              <Icon name={icon} />
              {title}
            </h2>
            <p>{description}</p>
            <Link className="action" prefetch={false} href={href}>
              {label}
            </Link>
          </section>
        ))}
      </div>
    </>
  );
}
