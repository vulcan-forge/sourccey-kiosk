import { readFileSync } from "node:fs";
import { join } from "node:path";
import MaintenanceGuide from "./maintenance-guide";

// Inline only on these exported routes. WebKit can decode the original art
// without a separate request through the kiosk's custom URL scheme.
function drawing(name: string) {
  const bytes = readFileSync(join(process.cwd(), "public", name));
  return "data:image/webp;base64," + bytes.toString("base64");
}

export default function MaintenancePage({ qa = false }: { qa?: boolean }) {
  return (
    <MaintenanceGuide
      qa={qa}
      pose={drawing("calibration-pose.webp")}
      shoulder={drawing("shoulder-alignment.webp")}
    />
  );
}
