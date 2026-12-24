// Files: browse a USB drive or a share on another computer and import from it,
// through importd.
//
// The sidebar lists USB drives plugged in and the computers sharing files on the
// network (found with Bonjour). Choosing a computer asks you to log in to it,
// unless importd kept a login from before; then the shares it offers you are
// listed under it. Choosing a drive or share lists what's in it in the main
// area, as a tree table (see listing.ts).
//
// Passwords never stay in this app: it hands one to importd, which checks it
// against the computer and keeps it in secretsd (encrypted, readable only by
// importd). The app only learns who is logged in where (`logins`), and logging
// out has importd forget the password (`logout`).

import {
  button,
  dialog,
  hstack,
  icon,
  label,
  memo,
  onCleanup,
  openWindow,
  request,
  signal,
  split,
  textField,
  vstack,
  type AppAction,
  type Computer,
  type ComputersResult,
  type DrivesResult,
  type Login,
  type LoginsResult,
  type SharesResult,
  type Source,
  type UsbDrive,
} from "@idealos/sdk";
import { listing } from "./listing.ts";
import { computerKey, loginFor, reachOf, shareOn, sidebarRows, typedComputer, type Place, type SharesState } from "./places.ts";
import { sidebar } from "./sidebar.ts";
import { countText } from "../../../sdk/src/count.ts";

const IMPORT = "import";
/** How often to look for USB drives plugged in or taken out. */
const DRIVES_EVERY_MS = 3000;
/** How often to ask the network again (each look takes a second or two). */
const LOOK_EVERY_MS = 15_000;
/** Logging in to a computer that's slow to answer can take a while. */
const SLOW = { timeoutMs: 60_000 };

/** What the window does by name, set once it's built: a function, so it
 * follows what's shown. */
let actions = (): AppAction[] => [];

await openWindow({
  title: "Files",
  width: 900,
  height: 600,
  menu: [{ action: "files.import" }, { action: "files.connect" }, { action: "refresh" }],
  actions: () => actions(),
}, () => {
  const [drives, setDrives] = signal<UsbDrive[]>([]);
  const [found, setFound] = signal<Computer[]>([]);
  const [typed, setTyped] = signal<Computer[]>([]);
  const [logins, setLogins] = signal<Login[]>([]);
  const [shares, setShares] = signal<ReadonlyMap<string, SharesState>>(new Map());
  const [chosen, setChosen] = signal<Place | undefined>(undefined);

  // The login dialog: which computer it's for, and what's typed.
  const [loggingIn, setLoggingIn] = signal<Computer | null>(null);
  const [account, setAccount] = signal("");
  const [password, setPassword] = signal("");
  const [asking, setAsking] = signal(false);
  const [problem, setProblem] = signal("");
  // The connect dialog, for a computer Bonjour didn't find.
  const [connecting, setConnecting] = signal(false);
  const [address, setAddress] = signal("");

  const computers = () => [...found(), ...typed().filter((t) => !found().some((f) => reachOf(f).host === t.host))];
  const rows = () => sidebarRows(drives(), computers(), logins(), shares());

  const setSharesOf = (key: string, s: SharesState | undefined) =>
    setShares((m) => {
      const next = new Map(m);
      if (s === undefined) next.delete(key);
      else next.set(key, s);
      return next;
    });

  // Only a change is set, so the sidebar isn't rebuilt every time.
  const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
  const lookForDrives = () =>
    request<DrivesResult>(IMPORT, "drives").then((r) => !same(r.drives, drives()) && setDrives(r.drives), () => {});
  const lookForComputers = () =>
    request<ComputersResult>(IMPORT, "computers", null, SLOW).then(
      (r) => {
        if (!same(r.computers, found())) setFound(r.computers);
        listKnownShares();
      },
      () => {},
    );
  const readLogins = () =>
    request<LoginsResult>(IMPORT, "logins").then(
      (r) => {
        if (!same(r.logins, logins())) setLogins(r.logins);
        listKnownShares();
      },
      () => {},
    );
  void lookForDrives();
  void lookForComputers();
  void readLogins();
  const timers = [
    setInterval(() => void lookForDrives(), DRIVES_EVERY_MS),
    setInterval(() => void lookForComputers(), LOOK_EVERY_MS),
  ];
  onCleanup(() => timers.forEach(clearInterval));

  /** List the shares of computer `c` as `login`, with the password importd kept. */
  const listShares = async (c: Computer, login: Login) => {
    const key = computerKey(c);
    setSharesOf(key, "loading");
    try {
      const r = await request<SharesResult>(IMPORT, "shares", { ...reachOf(c), user: login.user }, SLOW);
      setSharesOf(key, r.shares);
    } catch (e) {
      setSharesOf(key, { failed: (e as Error).message });
    }
  };
  /** Each computer logged in to whose shares aren't listed yet. */
  const listKnownShares = () => {
    for (const c of computers()) {
      const login = loginFor(c, logins());
      if (login && !shares().has(computerKey(c))) void listShares(c, login);
    }
  };

  /** Look at the network again now, and list every share again. */
  const rescan = () => {
    void lookForDrives();
    for (const c of computers()) {
      const login = loginFor(c, logins());
      if (login) void listShares(c, login);
    }
    void lookForComputers();
  };

  const askToLogIn = (c: Computer) => {
    setLoggingIn(c);
    setPassword("");
    setProblem("");
  };
  const choose = (p: Place) => {
    setChosen(p);
    if (p.kind === "computer" && !p.login) askToLogIn(p.computer);
  };

  const logIn = async () => {
    const c = loggingIn();
    const user = account().trim();
    if (!c || asking()) return;
    if (!user) return setProblem("Type your account name.");
    if (!password()) return setProblem("Type your password.");
    setAsking(true);
    setProblem("");
    try {
      const params = { ...reachOf(c), user, password: password() };
      const r = await request<SharesResult>(IMPORT, "shares", params, SLOW);
      setSharesOf(computerKey(c), r.shares);
      setLogins((l) => [...l.filter((x) => x.host !== reachOf(c).host), { host: reachOf(c).host, user }]);
      setLoggingIn(null);
      setPassword("");
      void readLogins();
    } catch (e) {
      setProblem((e as Error).message);
    } finally {
      setAsking(false);
    }
  };

  const logOut = async (c: Computer) => {
    const login = loginFor(c, logins());
    if (!login) return;
    try {
      await request(IMPORT, "logout", login);
    } catch {
      // Forgotten or not, the app stops using it.
    }
    const key = computerKey(c);
    setLogins((l) => l.filter((x) => x !== login));
    setSharesOf(key, undefined);
    const p = chosen();
    if (p && (p.kind === "computer" || p.kind === "share") && computerKey(p.computer) === key) {
      setChosen({ kind: "computer", key, computer: c });
    }
    void readLogins();
  };

  const connect = () => {
    const c = typedComputer(address());
    if (!c) return;
    setTyped((t) => [...t.filter((x) => x.host !== c.host), c]);
    setConnecting(false);
    setAddress("");
    const login = loginFor(c, logins());
    setChosen({ kind: "computer", key: computerKey(c), computer: c, ...(login ? { login } : {}) });
    if (login) void listShares(c, login);
    else askToLogIn(c);
  };

  // The chosen row as the sidebar has it now (a computer's login may have changed).
  const place = () => rows().find((r) => r.key === chosen()?.key) ?? chosen();
  // Kept while it's the same source, so the listing isn't opened again as the
  // sidebar changes around it.
  const source = memo((): Source | null => {
    const p = place();
    if (p?.kind === "drive") return { drive: { serial: p.drive.serial } };
    if (p?.kind === "share") return shareOn(p.computer, p.login.user, p.share.name);
    return null;
  }, same);
  const title = () => {
    const p = place();
    if (p?.kind === "drive") return p.drive.label ?? "USB drive";
    if (p?.kind === "share") return `${p.share.name} on ${p.computer.name}`;
    return "";
  };
  const chosenComputer = () => {
    const p = place();
    return p?.kind === "computer" ? p : undefined;
  };
  const sharesText = () => {
    const p = chosenComputer();
    const s = p && shares().get(p.key);
    if (!p?.login) return `Log in to ${p?.computer.name ?? "it"} to see the folders it shares.`;
    if (s === undefined || s === "loading") return "Listing shares…";
    if ("failed" in s) return `Couldn't list its shares: ${s.failed}`;
    if (s.length === 0) return `It shares no folders with ${p.login.user}.`;
    return `It shares ${countText(s.length, "folder", "folders")}: choose one in the sidebar.`;
  };

  // A computer: who you're logged in as, and logging in or out.
  const computerPanel = vstack(
    { grow: 1, gap: 12, padding: 24, align: "center", justify: "center", hidden: () => chosenComputer() === undefined },
    icon({ name: "monitor", size: 48, color: "$muted" }),
    label({ text: () => chosenComputer()?.computer.name ?? "", size: 18, weight: "bold" }),
    label({
      text: () => (chosenComputer()?.login ? `Logged in as ${chosenComputer()!.login!.user}` : "Not logged in"),
      color: "$muted",
    }),
    label({ text: sharesText, color: "$muted", size: 13 }),
    hstack(
      { gap: 8 },
      button({
        icon: "log-in",
        label: "Log in…",
        class: "primary",
        hidden: () => chosenComputer()?.login !== undefined,
        onClick: () => chosenComputer() && askToLogIn(chosenComputer()!.computer),
      }),
      button({
        icon: "log-out",
        label: "Log out",
        hidden: () => chosenComputer()?.login === undefined,
        onClick: () => chosenComputer() && void logOut(chosenComputer()!.computer),
      }),
    ),
  );
  const nothing = vstack(
    { grow: 1, align: "center", justify: "center", hidden: () => place() !== undefined },
    label({ text: "Choose a drive or a computer on the network.", color: "$muted" }),
  );

  const loginDialog = dialog(
    { hidden: () => loggingIn() === null, onCancel: () => setLoggingIn(null), gap: 12, padding: 20, w: 400 },
    label({ text: () => `Log in to ${loggingIn()?.name ?? ""}`, size: 18, weight: "bold" }),
    label({ text: "Your account on that computer. Files keeps the password safely, so you only log in once.", color: "$muted", size: 13 }),
    textField({ placeholder: "Account name", value: account, onChange: setAccount, onSubmit: () => void logIn() }),
    textField({ placeholder: "Password", secret: true, value: password, onChange: setPassword, onSubmit: () => void logIn() }),
    label({ text: problem, color: "$danger", size: 13, hidden: () => !problem() }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: () => setLoggingIn(null) }),
      button({ label: () => (asking() ? "Logging in…" : "Log in"), class: "primary", onClick: () => void logIn() }),
    ),
  );
  const connectDialog = dialog(
    { hidden: () => !connecting(), onCancel: () => setConnecting(false), gap: 12, padding: 20, w: 400 },
    label({ text: "Connect to server", size: 18, weight: "bold" }),
    label({ text: "A computer's name or address, for one not listed: nas.local or 192.168.1.20.", color: "$muted", size: 13 }),
    textField({ placeholder: "Server address", value: address, onChange: setAddress, onSubmit: connect }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: () => setConnecting(false) }),
      button({ label: "Connect", class: "primary", onClick: connect }),
    ),
  );

  const files = listing({ source, title, hidden: () => source() === null });
  actions = (): AppAction[] => [
    ...files.actions(),
    { id: "files.connect", label: "Connect to Server…", run: () => setConnecting(true) },
    {
      id: "refresh",
      label: "Rescan",
      run: () => {
        rescan();
        files.rescan();
      },
    },
  ];

  return vstack(
    { grow: 1 },
    split(
      { ratio: 0.28, grow: 1 },
      sidebar({
        rows,
        chosen: () => chosen()?.key,
        choose,
        logOut: (p) => (p.kind === "computer" || p.kind === "share") && void logOut(p.computer),
        rescan,
        connect: () => setConnecting(true),
      }),
      vstack(
        { grow: 1 },
        files.node,
        computerPanel,
        nothing,
      ),
    ),
    loginDialog,
    connectDialog,
  );
});
