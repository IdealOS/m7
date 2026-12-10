// Time zones on the device: the default (run with TZ=...) and named ones, from
// app-host's built-in tzdb. Date's own getters use the C library's (zoneinfo).
const at = Date.UTC(2026, 6, 1, 12, 0, 0); // 12:00 UTC, 1 July 2026
const time = (timeZone) =>
  new Date(at).toLocaleTimeString("en-GB", { timeZone, timeZoneName: "short" });
console.log(`intl-bench: default zone ${new Intl.DateTimeFormat().resolvedOptions().timeZone}, ${new Date(at).toLocaleTimeString("en-GB")}`);
for (const z of ["Europe/Paris", "Asia/Tokyo", "America/Los_Angeles", "Asia/Kolkata"]) console.log(`intl-bench: ${z} ${time(z)}`);
console.log(`intl-bench: Date.getHours ${new Date(at).getHours()}`);
__idealos.exit(0);
