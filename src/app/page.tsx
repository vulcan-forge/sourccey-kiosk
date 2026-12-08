import { Overview, Pairing } from "@/components/station";
import { SoftwareUpdates } from "@/components/software-updates";
import pkg from "../../package.json";
export default function Home() {
  return (
    <>
      <small>Robot overview</small>
      <h1>Hello, Sourccey.</h1>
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
