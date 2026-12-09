import Controls from "@/components/controls";
import { Logs } from "@/components/station";
export default function Robot() {
  return (
    <>
      <div className="page-heading">
        <h1>Robot Control</h1>
      </div>
      <Controls />
      <Logs />
    </>
  );
}
