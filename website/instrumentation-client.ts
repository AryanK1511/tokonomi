import { startAnalytics } from "./app/analytics";

if (location.hostname === "tokonomi.sh") {
  startAnalytics();
}
