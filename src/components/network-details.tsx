import { Icon } from "./icon";
import type { Network } from "./network-settings";

export function NetworkDetails({ net }: { net: Network }) {
  const adapters = net.devices.filter(
    ([, type]) => type === "wifi" || type === "ethernet",
  );
  if (!adapters.length) return <p>No network adapters detected.</p>;
  return (
    <div className="network-details">
      {adapters.map(([id, type, state]) => {
        const address = net.addresses?.[id];
        const wifi = type === "wifi";
        return (
          <section key={id}>
            <h3>
              <Icon name={wifi ? "network" : "ethernet"} />
              {wifi ? "Wi-Fi" : "Ethernet"}
              <small>
                {id} · {state}
              </small>
            </h3>
            <dl>
              {address?.ips.map((ip) => (
                <div key={ip}>
                  <dt>{ip.includes(":") ? "IPv6" : "IPv4"}</dt>
                  <dd>{ip}</dd>
                </div>
              ))}
              <div>
                <dt>MAC address</dt>
                <dd>{address?.mac || "Unavailable"}</dd>
              </div>
            </dl>
          </section>
        );
      })}
    </div>
  );
}
