import Settings from "@/components/settings";
import { Pairing } from "@/components/station";

export default function Page() {
  return (
    <>
      <div className="page-heading">
        <small>YOUR ROBOT</small>
        <h2>General</h2>
        <p>Display, SSH credentials and Vulcan pairing.</p>
      </div>
      <Settings />
      <Pairing />
    </>
  );
}
