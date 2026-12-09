import Controls from "@/components/controls";
import { Logs } from "@/components/station";
export default function Robot() {
  return (
    <>
      <div className="page-heading">
        <h1>Robot Control</h1>
        <p>Manage observations, incoming actions and local movement.</p>
      </div>
      <Controls />
      <Logs />
    </>
  );
}
