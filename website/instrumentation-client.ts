import { startAnalytics } from "./lib/analytics";

if (location.hostname === "tokonomi.sh") {
  startAnalytics();
}
