import { useEffect, useState } from "react";
import { loadReport } from "./report";

const initial = { month: "", account: "" };

export function App() {
  const [controls, setControls] = useState(initial);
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

  return <main aria-busy={busy}>
    <h1>SpaceParts | Sales vs Budget</h1>
    {error && <p role="alert">{error}</p>}
    {report && <>
      <label>Month <select value={controls.month}
        onChange={e => setControls({ ...controls, month: e.target.value })}>
        <option value="">All months</option>
        {report.months.map(({ label }) => <option key={label}>{label}</option>)}
      </select></label>
      <button onClick={() => setControls(initial)}>Reset</button>
      <h2>Key Accounts</h2>
      {report.accounts.map(({ label, value }) => <div key={label}>
        <button aria-pressed={controls.account === label}
          onClick={() => setControls({ ...controls, account: controls.account === label ? "" : label })}>
          {label} <meter min={0} max={1650} value={value} />
        </button>
      </div>)}
      <h2>Sales (EUR)</h2>
      <output>{report.kpis[0].value}</output>
      <h2>Product Types</h2>
      {report.types.map(row => <div key={row.label}>{row.label}: {row.value}</div>)}
      <h2>Trend</h2>
      {report.trend.map(row => <div key={row.label}>{row.label}: {row.value}</div>)}
    </>}
  </main>;
}
