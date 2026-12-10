// First touch of Intl: one date format, then exit. Its wall time minus exit.js's
// is what the first touch costs.
new Intl.DateTimeFormat().format(0);
__idealos.exit(0);
