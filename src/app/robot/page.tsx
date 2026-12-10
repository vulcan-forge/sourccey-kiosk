import Controls from "@/components/controls";
import { Logs } from "@/components/station";
export default function Robot() {
  return (
    <>
      <h1 className="sr-only">Robot control</h1>
      <section className="box robot-controls">
        <Controls />
        <Logs />
      </section>
    </>
  );
}
