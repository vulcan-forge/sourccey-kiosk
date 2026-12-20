import { HeaderStatus, Nav } from "@/components/station";
import Image from "next/image";
import Link from "next/link";
import { UpdateActivity } from "@/components/update-activity";
import { IdleScreen } from "@/components/idle-screen";
import { TouchKeyboard } from "@/components/touch-keyboard";
import type { Metadata, Viewport } from "next";
import "./globals.css";

export const metadata: Metadata = {
  title: "Sourccey Kiosk",
  description: "Your Sourccey robot's local control interface.",
  robots: { index: false, follow: false },
  icons: { icon: "/sourccey-logo.png" },
};

export const viewport: Viewport = {
  width: "device-width",
  initialScale: 1,
  themeColor: "#1e293b",
  colorScheme: "dark",
};

export default function RootLayout({
  children,
}: Readonly<{ children: React.ReactNode }>) {
  return (
    <html lang="en">
      <body>
        <header className="app-header">
          <Link className="brand" href="/" prefetch={false}>
            <Image
              src="/sourccey-logo.png"
              alt="Sourccey Logo"
              width={48}
              height={48}
              priority
            />
            <span>Sourccey</span>
          </Link>
          <HeaderStatus />
        </header>
        <div className="shell">
          <Nav />
          <UpdateActivity>
            <main>{children}</main>
          </UpdateActivity>
        </div>
        <TouchKeyboard />
        <IdleScreen />
      </body>
    </html>
  );
}
