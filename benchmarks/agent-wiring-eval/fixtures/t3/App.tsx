import { useState } from "react";
import { FilterReport, initial } from "./FilterReport";
import { Highlights } from "./Highlights";

export function App() {
  const [controls, setControls] = useState(initial);
  const [highlight, setHighlight] = useState(location.hash === "#highlight");
  return <>
    {!controls.drill && <label>
      <input type="checkbox" checked={highlight} onChange={event => {
        setControls({ ...controls, bar: undefined });
        setHighlight(event.target.checked);
      }} />Highlight
    </label>}
    {highlight ? <>
      <p>Filters: {[controls.month, ...controls.systems, ...controls.productTypes].filter(Boolean).join(", ") || "none"}</p>
      <Highlights slicers={controls} onReset={() => setControls(initial)} />
    </> : <FilterReport controls={controls} setControls={setControls} />}
  </>;
}
