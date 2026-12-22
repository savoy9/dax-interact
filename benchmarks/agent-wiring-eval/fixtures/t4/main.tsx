import { createRoot } from "react-dom/client";
import { App } from "./App";
import { Advanced } from "./Advanced";

createRoot(document.getElementById("root")!).render(<><App /><Advanced /></>);
