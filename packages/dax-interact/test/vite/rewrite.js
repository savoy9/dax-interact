import { DaxClient } from "dax-interact";

export async function rewrite() {
  const client = new DaxClient();
  try {
    const prepared = await client.prepare({
      dax: 'EVALUATE ROW("Count", @Count)',
      parameters: { Count: { kind: "scalar" } },
    });
    return await prepared.rewrite({ parameters: { Count: 7 } });
  } finally {
    client.dispose();
  }
}
