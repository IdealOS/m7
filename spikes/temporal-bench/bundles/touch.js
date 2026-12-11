// First touch of Temporal: today's date, then exit. Its wall time minus
// exit.js's is what the first touch costs.
Temporal.Now.plainDateISO().toString();
__idealos.exit(0);
