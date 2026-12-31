import {
  CheckCheck,
  ChevronDown,
  ChevronLeft,
  Circle,
  CircleDot,
  Globe,
  Plus,
  Search,
  Star,
  Trash2,
  X,
} from "lucide-react";
import { useState } from "react";
import type { ReactNode } from "react";
import {
  Button,
  Dialog,
  DialogTrigger,
  FieldError,
  Form,
  GridList,
  GridListItem,
  Heading,
  Input,
  Label,
  ListBox,
  ListBoxItem,
  Modal,
  Popover,
  SearchField,
  Select,
  SelectValue,
  TextField,
  ToggleButton,
} from "react-aria-components";
import type { Selection } from "react-aria-components";
import {
  byline,
  dateText,
  feedName,
  feedUrl,
  shownItems,
  sortedFeeds,
  subscribed,
  unreadCounts,
  words,
} from "../../../apps/feeds/src/feeds.ts";
import type { Choice, Feed, Item } from "../../../apps/feeds/src/feeds.ts";
import { Article } from "./Article.tsx";
import { hasWords } from "./article.ts";
import type { FeedStore } from "./feedStore.ts";
import { PanelToggle } from "./PanelToggle.tsx";
import { useCollapsed } from "./stored.ts";

interface Props {
  store: FeedStore;
  now: number;
  onOpenLink(url: string): void;
  /** Why a link wasn't followed. */
  problem: string | null;
  onProblemSeen(): void;
  /** On a phone, where an article covers the list: goes back from the list to the lists. */
  onLists?: () => void;
  /** What goes along the bottom. */
  children: ReactNode;
}

/** The items a list starts with, and how many more each time. */
const SHOWN = 120;

const itemTitle = (i: Item) => i.title || i.summary || "Untitled";

/** The device's news feeds: the items to pick from, and the one that's open. */
export function Feeds({ store, now, onOpenLink, problem, onProblemSeen, onLists, children }: Props) {
  const { feeds, items, article } = store;
  const [picked, setPicked] = useState<Choice>({ kind: "unread" });
  const [query, setQuery] = useState("");
  const [shown, setShown] = useState(SHOWN);
  // Those read since "Unread" was picked, which stay until something else is.
  const [justRead, setJustRead] = useState<ReadonlySet<string>>(new Set());
  const [narrow, setNarrow] = useCollapsed("feeds");
  const collapsed = narrow && !onLists;
  const feed = picked.kind === "feed" ? feeds.find((f) => f.id === picked.id) : undefined;
  // Every feed, once the one picked is gone.
  const choice: Choice = picked.kind === "feed" && !feed ? { kind: "all" } : picked;
  const ofChoice =
    choice.kind === "unread"
      ? shownItems(
          items.map((i) => (justRead.has(i.id) ? { ...i, read: false } : i)),
          choice,
          words(query),
        )
      : shownItems([...items], choice, words(query));
  const read = new Set(items.filter((i) => i.read).map((i) => i.id));
  const unread = ofChoice.filter((i) => !read.has(i.id));
  const item = items.find((i) => i.id === article?.id);
  const feedOf = (i: Item) => feeds.find((f) => f.id === i.feed);
  const pick = (to: Choice) => {
    setPicked(to);
    setShown(SHOWN);
    setJustRead(new Set());
  };
  const select = (s: Selection) => {
    const id = s === "all" ? undefined : [...s][0];
    if (typeof id !== "string") return;
    setJustRead(new Set([...justRead, id]));
    store.open(id);
  };
  // On a phone the article covers all this.
  const covered = onLists !== undefined && item !== undefined;
  return (
    <main className="main">
      {onLists && (
        <Button className="back-button" onPress={onLists} isDisabled={covered}>
          <ChevronLeft size={22} aria-hidden /> Lists
        </Button>
      )}
      {store.error && (
        <p className="error" role="alert">
          {store.error} <Button onPress={store.clearError}>Dismiss</Button>
        </p>
      )}
      {problem && (
        <p className="error" role="alert">
          {problem} <Button onPress={onProblemSeen}>Dismiss</Button>
        </p>
      )}
      <div className="notes">
        <section className={collapsed ? "notes-side collapsed" : "notes-side"} aria-label="Items" inert={covered}>
          <header className="notes-header">
            <h1>Feeds</h1>
            {!onLists && (
              <PanelToggle name="the list of items" side="left" collapsed={collapsed} onCollapse={setNarrow} />
            )}
            <Subscribe
              feeds={feeds}
              onSubscribe={async (url) => {
                const id = await store.subscribe(url);
                if (id !== null) pick({ kind: "feed", id });
              }}
            />
          </header>
          {store.loaded && feeds.length === 0 ? (
            <p className="empty feeds-none">
              No feeds yet. To read the ones on your Moxon device, turn on Sync feeds in its Settings, under Backup. Or
              subscribe to one here.
            </p>
          ) : (
            <>
              <div className="feed-bar">
                <FeedChoice feeds={feeds} items={items} choice={choice} onPick={pick} />
                <Button
                  className="icon-button"
                  aria-label="Mark all as read"
                  isDisabled={unread.length === 0}
                  onPress={() => {
                    const ids = unread.map((i) => i.id);
                    setJustRead(new Set([...justRead, ...ids]));
                    store.mark(ids, { read: true });
                  }}
                >
                  <CheckCheck size={16} aria-hidden />
                </Button>
                {feed && <Unsubscribe feed={feed} onUnsubscribe={() => store.unsubscribe(feed.id)} />}
              </div>
              <SearchField className="notes-search" aria-label="Search items" value={query} onChange={setQuery}>
                <Search size={14} aria-hidden />
                <Input placeholder="Search" />
                <Button className="icon-button" aria-label="Clear search">
                  <X size={14} aria-hidden />
                </Button>
              </SearchField>
              {feed?.error && <p className="feed-problem">{feed.error}</p>}
              {store.loaded && (
                <GridList
                  className="notes-list"
                  aria-label="Items"
                  items={ofChoice.slice(0, shown)}
                  dependencies={[now, read.size, feeds]}
                  selectionMode="single"
                  selectionBehavior="replace"
                  disallowEmptySelection
                  selectedKeys={item ? [item.id] : []}
                  onSelectionChange={select}
                  renderEmptyState={() => <p className="empty">{nothing(choice, feed, query)}</p>}
                >
                  {(i) => (
                    <GridListItem
                      className={read.has(i.id) ? "note-row feed-item" : "note-row feed-item unread"}
                      textValue={read.has(i.id) ? itemTitle(i) : `Unread: ${itemTitle(i)}`}
                    >
                      <span className="note-name">{itemTitle(i)}</span>
                      <span className="note-about">
                        {i.starred && <Star size={11} fill="currentColor" aria-label="Starred" />}{" "}
                        <span>{dateText(i.date, now)}</span> {feedName(feedOf(i))}
                      </span>
                    </GridListItem>
                  )}
                </GridList>
              )}
              {ofChoice.length > shown && (
                <Button className="feeds-more" onPress={() => setShown(shown + SHOWN)}>
                  Show more
                </Button>
              )}
            </>
          )}
        </section>
        {item && article ? (
          <section className="note" aria-label="Article" key={item.id}>
            {onLists && (
              <Button className="back-button" onPress={() => store.open(null)}>
                <ChevronLeft size={22} aria-hidden /> Feeds
              </Button>
            )}
            <header className="feed-header">
              <div>
                <h1>{itemTitle(item)}</h1>
                <p className="muted">{byline(item, feedOf(item))}</p>
              </div>
              <ToggleButton
                className="icon-button"
                aria-label="Star"
                isSelected={item.starred}
                onChange={(starred) => store.mark([item.id], { starred })}
              >
                <Star size={16} fill={item.starred ? "currentColor" : "none"} aria-hidden />
              </ToggleButton>
              <Button
                className="icon-button"
                aria-label={item.read ? "Mark as unread" : "Mark as read"}
                onPress={() => store.mark([item.id], { read: !item.read })}
              >
                {item.read ? <Circle size={16} aria-hidden /> : <CircleDot size={16} aria-hidden />}
              </Button>
              {item.link && (
                <Button className="icon-button" aria-label="Open in browser" onPress={() => onOpenLink(item.link)}>
                  <Globe size={16} aria-hidden />
                </Button>
              )}
            </header>
            {/* It takes the focus, so the keyboard can scroll it. */}
            <article className="note-page feed-page" aria-label={itemTitle(item)} tabIndex={0}>
              {article.parts === null ? null : hasWords(article.parts) ? (
                <Article parts={article.parts} onOpenLink={onOpenLink} />
              ) : (
                <p>{item.summary || <span className="muted">This item has only a title.</span>}</p>
              )}
            </article>
          </section>
        ) : (
          <p className="note-none">{store.loaded && feeds.length > 0 ? "Nothing open" : ""}</p>
        )}
      </div>
      {children}
    </main>
  );
}

/** Why a list is empty. */
function nothing(choice: Choice, feed: Feed | undefined, query: string): string {
  if (query.trim()) return "Nothing found.";
  if (choice.kind === "unread") return "You've read everything.";
  if (choice.kind === "starred") return "Nothing is starred.";
  // The device names a feed when it first fetches it.
  if (feed && !feed.title && !feed.error)
    return "Your Moxon device hasn't fetched this feed yet. It does once it has synced, if Sync feeds is on in its Settings.";
  return "Nothing here yet.";
}

const keyOf = (c: Choice) => (c.kind === "feed" ? `feed ${c.id}` : c.kind);

interface ChoiceProps {
  feeds: readonly Feed[];
  items: readonly Item[];
  choice: Choice;
  onPick(c: Choice): void;
}

/** Picks which items to list: all, the unread or starred ones, or a feed's. */
function FeedChoice({ feeds, items, choice, onPick }: ChoiceProps) {
  const counts = unreadCounts([...items]);
  const unread = [...counts.values()].reduce((sum, n) => sum + n, 0);
  const options: { choice: Choice; name: string; count: number }[] = [
    { choice: { kind: "unread" }, name: "Unread", count: unread },
    { choice: { kind: "all" }, name: "All items", count: 0 },
    { choice: { kind: "starred" }, name: "Starred", count: 0 },
    ...sortedFeeds([...feeds]).map((f) => ({
      choice: { kind: "feed", id: f.id } as const,
      name: feedName(f),
      count: counts.get(f.id) ?? 0,
    })),
  ];
  return (
    <Select
      aria-label="Show"
      className="feed-choice"
      selectedKey={keyOf(choice)}
      onSelectionChange={(key) => {
        const to = options.find((o) => keyOf(o.choice) === key)?.choice;
        if (to && keyOf(to) !== keyOf(choice)) onPick(to);
      }}
    >
      <Button className="select-button">
        <SelectValue /> <ChevronDown size={14} aria-hidden />
      </Button>
      <Popover>
        <ListBox className="select-list feed-options">
          {options.map((o) => (
            <ListBoxItem key={keyOf(o.choice)} id={keyOf(o.choice)} textValue={o.name}>
              <span className="nav-label">{o.name}</span>
              {o.count > 0 && <span className="badge">{o.count}</span>}
            </ListBoxItem>
          ))}
        </ListBox>
      </Popover>
    </Select>
  );
}

interface SubscribeProps {
  feeds: readonly Feed[];
  onSubscribe(url: string): Promise<void>;
}

/** Asks for a feed's address. */
function Subscribe({ feeds, onSubscribe }: SubscribeProps) {
  const [typed, setTyped] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const change = (t: string) => {
    setTyped(t);
    setProblem(null);
  };
  return (
    <DialogTrigger onOpenChange={() => change("")}>
      <Button className="icon-button" aria-label="Subscribe to a feed">
        <Plus size={18} aria-hidden />
      </Button>
      <Modal className="modal" isDismissable>
        <Dialog className="dialog">
          {({ close }) => (
            <Form
              className="join-form"
              onSubmit={(e) => {
                e.preventDefault();
                const to = feedUrl(typed);
                if ("problem" in to) return setProblem(to.problem);
                const had = subscribed([...feeds], to.url);
                if (had) return setProblem(`You already follow ${feedName(had)}.`);
                close();
                void onSubscribe(to.url);
              }}
            >
              <Heading slot="title">Subscribe to a feed</Heading>
              <p className="muted">Your Moxon device fetches it. The address of the site is often enough.</p>
              <TextField className="field" autoFocus value={typed} onChange={change} isInvalid={problem !== null}>
                <Label>Address</Label>
                <Input inputMode="url" placeholder="example.com/feed.xml" autoCapitalize="off" spellCheck={false} />
                <FieldError className="field-problem">{problem}</FieldError>
              </TextField>
              <div className="dialog-buttons">
                <Button onPress={close}>Cancel</Button>
                <Button type="submit" className="primary-button">
                  Subscribe
                </Button>
              </div>
            </Form>
          )}
        </Dialog>
      </Modal>
    </DialogTrigger>
  );
}

function Unsubscribe({ feed, onUnsubscribe }: { feed: Feed; onUnsubscribe(): void }) {
  return (
    <DialogTrigger>
      <Button className="icon-button" aria-label="Unsubscribe">
        <Trash2 size={16} aria-hidden />
      </Button>
      <Modal className="modal" isDismissable>
        <Dialog className="dialog" role="alertdialog">
          {({ close }) => (
            <>
              <Heading slot="title">Unsubscribe from “{feedName(feed)}”?</Heading>
              <p className="muted">Its items go from your Moxon device too, with any you starred.</p>
              <div className="dialog-buttons">
                <Button onPress={close}>Cancel</Button>
                <Button
                  className="delete-button"
                  onPress={() => {
                    close();
                    onUnsubscribe();
                  }}
                >
                  Unsubscribe
                </Button>
              </div>
            </>
          )}
        </Dialog>
      </Modal>
    </DialogTrigger>
  );
}
