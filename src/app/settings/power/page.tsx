import PowerSettings from "@/components/power-settings";
export default function Page() {
  return (
    <>
      <div className="page-heading">
        <small>DISPLAY</small>
        <h2>Battery Data</h2>
        <p>Dim the touchscreen to save power when the robot is idle.</p>
      </div>
      <PowerSettings />
    </>
  );
}
