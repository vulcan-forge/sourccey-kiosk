import { Overview } from "@/components/station";
import manifest from "../../package.json";

export default function Home() {
  return (
    <>
      <Overview />
      <small className="home-version" aria-label="Kiosk version">
        v{manifest.version}
      </small>
    </>
  );
}
