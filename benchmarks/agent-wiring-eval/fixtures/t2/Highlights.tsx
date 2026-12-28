import { useEffect, useState } from "react";
import type { Bar, Controls } from "./report";
import type { Charts, Series } from "./chartModel";
import { load } from "./load";

export function Highlights({ slicers, onReset }: { slicers?: Controls; onReset?: () => void }) {
  const [bar, select] = useState<Bar>();
  const [charts, setCharts] = useState<Charts>();
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(true);
  useEffect(() => {
    let current = true;
    setBusy(true);
    setError(undefined);
    load(bar, slicers).then(
      data => { if (current) setCharts(data); },
      cause => { if (current) setError(String(cause)); },
    ).finally(() => { if (current) setBusy(false); });
    return () => { current = false; };
  }, [bar, slicers]);

  function chart(title: string, { all, highlighted }: Series, field?: Bar["field"]) {
    return <section aria-label={title}>
      <h2>{title}</h2>
      {all.rows.map(([group, sales], i) => {
        const value = String(group);
        const pressed = bar?.field === field && bar?.value === value;
        const text = `${value}: ${sales}` + (highlighted ? ` / ${highlighted.rows[i][1] ?? ""}` : "");
        return field
          ? <button key={value} aria-label={value} aria-pressed={pressed}
              onClick={() => select(pressed ? undefined : { field, value })}>{text}</button>
          : <div key={value}>{text}</div>;
      })}
    </section>;
  }

  return <main aria-busy={busy}>
    <h1>SpaceParts | Sales / highlighted Sales</h1>
    <button onClick={() => { select(undefined); onReset?.(); }}>Reset</button>
    {error && <p role="alert">{error}</p>}
    {charts && <>
      {chart("Key Accounts", charts.accounts, "KeyAccount")}
      {chart("Product Types", charts.types, "Type")}
      {chart("Trend", charts.trend)}
    </>}
  </main>;
}
