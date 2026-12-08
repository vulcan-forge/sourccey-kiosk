import Settings from "@/components/settings";
import { Logs, Pairing } from "@/components/station";
import { SoftwareUpdates } from "@/components/software-updates";
export default function Page() {
  return (
    <>
      <small>Device preferences</small>
      <h1>Settings</h1>
      <Settings />
      <SoftwareUpdates />
      <details className="box">
        <summary>Developer settings</summary>
        <Pairing developer />
      </details>
      <Logs />
    </>
  );
}
