import NetworkSettings from "@/components/network-settings";

export default function Page() {
  return (
    <>
      <div className="page-heading">
        <small>CONNECTIONS</small>
        <h2>Network</h2>
        <p>Connect to Wi-Fi or share your robot&apos;s network.</p>
      </div>
      <NetworkSettings />
    </>
  );
}
