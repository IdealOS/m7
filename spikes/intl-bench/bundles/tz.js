// A non-UTC time zone on the device: run with TZ=Europe/Paris. Intl uses
// app-host's built-in tzdb; Date's own getters use the C library's (zoneinfo).
const at = Date.UTC(2026, 6, 1, 12, 0, 0); // noon UTC = 14:00 in Paris (summer)
console.log(`intl-bench: default zone ${new Intl.DateTimeFormat().resolvedOptions().timeZone}`);
console.log(`intl-bench: toLocaleTimeString ${new Date(at).toLocaleTimeString("en-GB")}`);
console.log(`intl-bench: Asia/Kolkata ${new Date(at).toLocaleTimeString("en-GB", { timeZone: "Asia/Kolkata", timeZoneName: "short" })}`);
console.log(`intl-bench: Date.getHours ${new Date(at).getHours()}`);
__idealos.exit(0);
