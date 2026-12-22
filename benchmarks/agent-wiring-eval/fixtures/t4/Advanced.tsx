import { useState } from "react";
import type { Request, Result } from "./controls";
import { load } from "./load";
import accounts from "./queries/accounts.dax?raw";
import detail from "./queries/detailRows.dax?raw";
import packet from "./packet.dax?raw";

const templates = { accounts, detail, packet };

export function Advanced() {
  const [term, setTerm] = useState("");
  const [month, setMonth] = useState("2022-06");
  const [count, setCount] = useState(3);
  const [busy, setBusy] = useState(false);
  const [page, setPage] = useState<Request>();
  const [result, setResult] = useState<Result>();
  const [error, setError] = useState<string>();

  async function run(request: Request) {
    setBusy(true);
    setError(undefined);
    setResult(undefined);
    setPage(undefined);
    try {
      const data = await load(templates[request.target], request);
      setResult(data);
      if (request.target === "detail" && data.status === "ok" && data.next)
        setPage({ ...request, cursor: data.next });
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  return <fieldset disabled={busy} aria-busy={busy}>
    <legend>Advanced</legend>
    <button onClick={() => run({ target: "accounts", filter: "blank" })}>(Blank)</button>
    <button onClick={() => run({ target: "accounts" })}>Clear</button>
    <label>Search <input value={term} onChange={e => setTerm(e.target.value)} /></label>
    {(["contains", "startsWith"] as const).map(filter =>
      <button key={filter} disabled={!term} onClick={() => run({ target: "accounts", filter, term })}>{filter}</button>)}
    <label>Ranking month <select value={month} onChange={e => setMonth(e.target.value)}>
      <option>2022-06</option><option>2022-07</option>
    </select></label>
    <label>Count <input type="number" min="1" value={count} onChange={e => setCount(e.target.valueAsNumber)} /></label>
    <button onClick={() => run({ target: "accounts", filter: "topN", month, count })}>Top N</button>
    {(["asc", "desc"] as const).map(direction =>
      <button key={direction} onClick={() => run({ target: "detail", direction })}>Detail {direction}</button>)}
    <button disabled={!page} onClick={() => page && run(page)}>Next</button>
    <button onClick={() => run({ target: "packet", month })}>Fused packet</button>
    {error && <p role="alert">{error}</p>}
    {result && (result.status === "ok" ? <output>{JSON.stringify(result.rows)}</output> :
      <p role="alert">{result.status}: {result.diagnostics.map(d => `${d.code}: ${d.message}`).join("; ")}</p>)}
  </fieldset>;
}
