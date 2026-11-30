import { useMemo, useState } from "react";
import { CopyButton, EmptyState, Notice, PageHeader } from "../components/bits";
import { api } from "../lib/api";
import { useAuth } from "../lib/auth";
import { maskKey, poolSubtitle } from "../lib/format";
import { usePoll } from "../lib/hooks";
import { replaceKey, snippetsForPool, type Framework, type Snippet } from "../lib/snippets";

function SnippetCard({ framework, snippets, display }: { framework: Framework; snippets: Snippet[]; display: (code: string) => string }) {
  const [lang, setLang] = useState(snippets[0]?.language);
  const current = snippets.find((s) => s.language === lang) ?? snippets[0];
  if (!current) return null;
  const titleId = `snippet-${current.id}`;
  return (
    <section className="snippet" aria-labelledby={titleId}>
      <div className="snippet__head">
        <h3 id={titleId} className="snippet__title">
          {framework}
        </h3>
        <div className="langs" role="group" aria-label={`${framework} language`}>
          {snippets.map((s) => (
            <button
              key={s.id}
              type="button"
              className="lang"
              aria-pressed={s.language === current.language}
              onClick={() => setLang(s.language)}
            >
              {s.language}
            </button>
          ))}
        </div>
      </div>
      <div className="snippet__body">
        <pre className="code" tabIndex={0} aria-label={`${framework} ${current.language} snippet`}>
          <code data-testid={`code-${framework}-${current.language}`}>{display(current.code)}</code>
        </pre>
        <CopyButton text={current.code} className="snippet__copy" />
      </div>
    </section>
  );
}

export function ConnectPage() {
  const { key, expired } = useAuth();
  const q = usePoll(() => api.pools(), 0, "pools-connect", expired);
  const pools = useMemo(() => q.data ?? [], [q.data]);
  const [poolName, setPoolName] = useState<string | null>(null);
  const [reveal, setReveal] = useState(false);
  const pool = pools.find((p) => p.name === poolName) ?? pools[0];
  const snippets = useMemo(() => (pool ? snippetsForPool(pool, location.origin, key) : []), [pool, key]);
  const groups = useMemo(() => {
    const m = new Map<Framework, Snippet[]>();
    for (const s of snippets) m.set(s.framework, [...(m.get(s.framework) ?? []), s]);
    return [...m.entries()];
  }, [snippets]);
  const display = (code: string) => (key && !reveal ? replaceKey(code, key, maskKey(key)) : code);

  return (
    <>
      <PageHeader title="Connect" kicker="One URL for every runner">
        {key ? (
          <button type="button" className="button" aria-pressed={reveal} onClick={() => setReveal((r) => !r)}>
            {reveal ? "Hide key" : "Reveal key"}
          </button>
        ) : null}
      </PageHeader>
      {!key ? (
        <Notice tone="info">
          Your key is kept in memory only, so after a reload the snippets show <code>&lt;YOUR_API_KEY&gt;</code>. Sign out
          and in again to fill it in.
        </Notice>
      ) : null}
      {q.error && q.error.status !== 401 ? <Notice>{q.error.message}</Notice> : null}
      {q.loading && !q.data ? (
        <p className="loading" role="status">
          Loading pools…
        </p>
      ) : !pool ? (
        <EmptyState title="No pools to connect to" />
      ) : (
        <>
          <label className="select-field select-field--wide">
            <span className="select-field__label">Pool</span>
            <select className="select" value={pool.name} onChange={(e) => setPoolName(e.target.value)}>
              {pools.map((p) => (
                <option key={p.name} value={p.name}>
                  {p.name} — {poolSubtitle(p)}
                </option>
              ))}
            </select>
          </label>
          <div className="snippets" key={pool.name}>
            {groups.map(([fw, list]) => (
              <SnippetCard key={fw} framework={fw} snippets={list} display={display} />
            ))}
          </div>
        </>
      )}
    </>
  );
}
