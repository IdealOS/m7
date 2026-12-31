import { ChevronLeft, Play } from "lucide-react";
import { useEffect, useState } from "react";
import type { ReactNode } from "react";
import { Button, TextArea, TextField } from "react-aria-components";
import { PanelToggle } from "./PanelToggle.tsx";
import type { Backend, QueryResult, View } from "./backend.ts";
import { EXAMPLES } from "./query.ts";
import type { QueryState } from "./query.ts";
import { useCollapsed } from "./stored.ts";

interface Props {
  backend: Backend;
  query: QueryState;
  /** Why the document last asked for wasn't shown. */
  problem: string | null;
  /** Shows the document of a row that is one. */
  onOpen(id: string): void;
  /** On a phone, goes back to the lists. */
  onLists?: () => void;
  /** What goes along the bottom. */
  children: ReactNode;
}

/** A question for the database in SQL, and its answer. It can only read. */
export function Query({ backend, query, problem, onOpen, onLists, children }: Props) {
  const { sql, setSql, run, busy, result, error } = query;
  const [views, setViews] = useState<View[]>([]);
  const [narrow, setNarrow] = useCollapsed("query");
  const collapsed = narrow && !onLists;
  useEffect(() => {
    let live = true;
    backend.views().then(
      (v) => live && setViews(v),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [backend]);
  return (
    <main className="main">
      {onLists && (
        <Button className="back-button" onPress={onLists}>
          <ChevronLeft size={22} aria-hidden /> Lists
        </Button>
      )}
      <header className="main-header">
        <h1>Query</h1>
      </header>
      <div className="query">
        <div className="query-main">
          <TextField aria-label="SQL" className="query-box" value={sql} onChange={setSql}>
            <TextArea
              rows={5}
              spellCheck={false}
              autoCorrect="off"
              autoCapitalize="off"
              placeholder="SELECT title, artist FROM tracks WHERE genre = 'jazz'"
              onKeyDown={(e) => {
                if (e.key !== "Enter" || !(e.metaKey || e.ctrlKey)) return;
                e.preventDefault();
                run(sql);
              }}
            />
          </TextField>
          <div className="query-bar">
            <Button className="primary-button" isDisabled={busy || !sql.trim()} onPress={() => run(sql)}>
              <Play size={13} aria-hidden /> {busy ? "Running…" : "Run"}
            </Button>
            {!onLists && <span className="query-hint">⌘ Return</span>}
          </div>
          {(error ?? problem) && (
            <p className="query-error" role="alert">
              {error ?? problem}
            </p>
          )}
          {result && <Results result={result} onOpen={onOpen} />}
        </div>
        <aside className={collapsed ? "query-side collapsed" : "query-side"}>
          {!onLists && <PanelToggle name="the examples" side="right" collapsed={collapsed} onCollapse={setNarrow} />}
          <section aria-label="Examples">
            <h2>Examples</h2>
            <ul>
              {EXAMPLES.map((e) => (
                <li key={e.name}>
                  <Button className="link-button" onPress={() => run(e.sql)}>
                    {e.name}
                  </Button>
                </li>
              ))}
            </ul>
          </section>
          <section aria-label="Views">
            <h2>What you can ask about</h2>
            <dl>
              {views.map((v) => (
                <div key={v.name}>
                  <dt>{v.name}</dt>
                  <dd>{v.columns.join(", ")}</dd>
                </div>
              ))}
            </dl>
          </section>
        </aside>
      </div>
      {children}
    </main>
  );
}

function Results({ result, onOpen }: { result: QueryResult; onOpen(id: string): void }) {
  const { columns, rows, truncated } = result;
  // A document's id opens it, and is no use to read.
  const id = columns.indexOf("id");
  const shown = columns.map((name, at) => ({ name, at })).filter(({ at }) => at !== id || columns.length === 1);
  const first = shown[0]?.at;
  const said = rows.length === 1 ? "1 row" : `${rows.length.toLocaleString()} rows`;
  return (
    <>
      <p className="query-count" role="status">
        {rows.length === 0 ? "Nothing matches." : truncated ? `The first ${said}.` : said}
      </p>
      {rows.length > 0 && (
        <div className="query-results">
          <table>
            <thead>
              <tr>
                {shown.map(({ name, at }) => (
                  <th key={at} scope="col">
                    {name}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row, n) => (
                <tr key={n}>
                  {shown.map(({ at }) => {
                    const value = row[at];
                    const doc = at === first ? row[id] : undefined;
                    const text = value === null || value === undefined ? "–" : String(value);
                    return (
                      <td key={at} className={typeof value === "number" ? "number" : undefined}>
                        {typeof doc === "string" ? (
                          <Button className="link-button" onPress={() => onOpen(doc)}>
                            {text}
                          </Button>
                        ) : (
                          text
                        )}
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </>
  );
}
