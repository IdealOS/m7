// listStatus: What a list shows in place of rows: "Loading…", then why it's empty.
import { listStatus, vstack } from "@idealos/sdk";

export default () =>
  vstack({ padding: 4 },
    listStatus({ padding: 12, loading: true }),
    listStatus({ padding: 12, loading: false, empty: "No books yet. Add one above." }));
