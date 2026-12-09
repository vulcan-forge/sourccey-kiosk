import { Overview, Pairing } from "@/components/station";
import { SoftwareUpdates } from "@/components/software-updates";
import pkg from "../../package.json";
export default function Home() {
  return (
    <>
      <Overview />
      <Pairing />
      <SoftwareUpdates />
      <details className="box">
        <summary>About this kiosk</summary>The local interface is available.
        Sourccey Kiosk v{pkg.version}
      </details>
    </>
  );
}
