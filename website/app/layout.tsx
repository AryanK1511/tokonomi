import { InstallerProvider } from "@/components/install";
import { RootProvider } from "fumadocs-ui/provider/next";
import "@fontsource-variable/space-grotesk";
import "@fontsource-variable/geist";
import "@fontsource/ibm-plex-mono/latin-400.css";
import "@fontsource/ibm-plex-mono/latin-500.css";
import "./globals.css";
import "./home/install.css";

export const metadata = {
  title: { default: "Tokonomi — AI coding activity", template: "%s · Tokonomi" },
  description:
    "Track token usage and investigate AI coding sessions across tools and machines in a self-hosted dashboard.",
};

export default function Layout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en" className="dark" suppressHydrationWarning>
      <body>
        <RootProvider
          theme={{ forcedTheme: "dark", defaultTheme: "dark", enableSystem: false, hotKey: false }}
        >
          <InstallerProvider>{children}</InstallerProvider>
        </RootProvider>
      </body>
    </html>
  );
}
