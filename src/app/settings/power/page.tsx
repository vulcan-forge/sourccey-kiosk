import PowerSettings from "@/components/power-settings";
export default function Page() {
  return (
    <>
      <div className="page-heading">
        <small>DISPLAY</small>
        <h2>Battery &amp; Power</h2>
        <p>Dim the touchscreen to save power when the robot is idle.</p>
      </div>
      <PowerSettings />
    </>
  );
}
