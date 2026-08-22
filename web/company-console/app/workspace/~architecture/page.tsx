import type { Metadata } from "next";

import ArchitectureMap from "@/architecture/components/ArchitectureMap";
import { ARCHITECTURE } from "@/architecture/graph";
import "@/architecture/components/keyframes.css";

export const metadata: Metadata = {
  title: "Architecture",
  // Handed out by link, not a search result.
  robots: { index: false, follow: false },
};

export default function ArchitectureMapPage() {
  return <ArchitectureMap data={ARCHITECTURE} />;
}
