import Controls from "@/components/controls";
import { Logs } from "@/components/station";
export default function Robot() {
  return (
    <>
      <small>Motion and maintenance</small>
      <h1>Robot controls</h1>
      <Controls />
      <Logs />
    </>
  );
}
