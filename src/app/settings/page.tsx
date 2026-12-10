import Settings from "@/components/settings";
import { Pairing } from "@/components/station";

export default function Page() {
  return (
    <>
      <div className="page-heading">
        <small>YOUR ROBOT</small>
        <h2>General</h2>
        <p>Account details and your connection to Vulcan.</p>
      </div>
      <Settings />
      <Pairing />
    </>
  );
}
