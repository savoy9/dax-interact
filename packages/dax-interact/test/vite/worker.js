import { rewrite } from "./rewrite.js";

rewrite().then(result => self.postMessage(result), error => self.postMessage({ error: String(error) }));
