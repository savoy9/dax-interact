import { useEffect, useState } from "react";
import { loadReport, type Bar, type Controls } from "./report";

export const initial: Controls = { month: "", systems: [], productTypes: [] };

export function App() {
  const [controls, setControls] = useState(initial);
  return <FilterReport controls={controls} setControls={setControls} />;
}

export function FilterReport({ controls, setControls }: {
  controls: Controls; setControls: (next: Controls) => void;
}) {
  const [report, setReport] = useState<Awaited<ReturnType<typeof loadReport>>>();
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(true);

  useEffect(() => {
    let current = true;
    setBusy(true);
    setError(undefined);
    loadReport(controls).then(
      data => { if (current) setReport(data); },
      cause => { if (current) setError(String(cause)); },
    ).finally(() => { if (current) setBusy(false); });
    return () => { current = false; };
  }, [controls]);

  function slicer(key: "systems" | "productTypes", name: string) {
    if (report?.page !== "overview") return;
    return <label>{name} <select multiple value={controls[key]}
      onChange={e => setControls({ ...controls, [key]: Array.from(e.target.selectedOptions, o => o.value) })}>
      {report[key].map(({ label }) => <option key={label}>{label}</option>)}
    </select></label>;
  }

  function bars(field: Bar["field"], rows: { label: string; value: number }[]) {
    return rows.map(({ label, value }) => {
      const pressed = controls.bar?.field === field && controls.bar.value === label;
      const item = { field, value: label };
      return <div key={label}>
        <button aria-label={label} aria-pressed={pressed}
          onClick={() => setControls({ ...controls, bar: pressed ? undefined : item })}>
          {label}: {value} <meter min={0} max={1650} value={value} />
        </button>
        <button onClick={() => setControls({ ...controls, drill: item })}>Detail: {label}</button>
      </div>;
    });
  }

  return <main aria-busy={busy}>
    <h1>SpaceParts | Sales vs Budget</h1>
    {error && <p role="alert">{error}</p>}
    <button onClick={() => setControls(initial)}>Reset</button>
    {report?.page === "overview" && <>
      <label>Month <select value={controls.month}
        onChange={e => setControls({ ...controls, month: e.target.value })}>
        <option value="">All months</option>
        {report.months.map(({ label }) => <option key={label}>{label}</option>)}
      </select></label>
      {slicer("systems", "System")}
      {slicer("productTypes", "Product Type")}
      <h2>Key Accounts</h2>
      <div role="group" aria-label="Key Accounts">{bars("KeyAccount", report.accounts)}</div>
      {report.kpis.map(({ label, value }) => <div key={label}>
        <h2>{label} (EUR)</h2>
        <output aria-label={label}>{value}</output>
      </div>)}
      <h2>Product Types</h2>
      <div role="group" aria-label="Product Types">{bars("Type", report.types)}</div>
      <h2>Trend</h2>
      <div role="group" aria-label="Trend">
        {report.trend.map(row => <div key={row.label}>{row.label}: {row.value}</div>)}
      </div>
    </>}
    {report?.page === "detail" && <>
      <h2>Detail: {report.drill.value}</h2>
      <button onClick={() => setControls({ ...controls, drill: undefined })}>Back to Overview</button>
      <div role="group" aria-label="Invoice rows">
        {report.detailRows.map(row => <div key={row.label}>{row.label}: {row.value}</div>)}
      </div>
      <output aria-label="Detail total">{report.detailTotals[0].value}</output>
    </>}
  </main>;
}
