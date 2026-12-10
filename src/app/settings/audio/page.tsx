import AudioSettings from "@/components/audio-settings";

export default function Page() {
  return (
    <>
      <div className="page-heading">
        <small>SOUND & PRIVACY</small>
        <h2>Audio</h2>
        <p>Independent controls for your microphone and speakers.</p>
      </div>
      <AudioSettings />
    </>
  );
}
