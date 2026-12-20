import { DaxClient } from "dax-interact";

export async function rewrite(options) {
  const client = new DaxClient(options);
  try {
    return await client.rewrite({
      dax: 'EVALUATE ROW("Count", @Count)',
      parameters: { Count: { kind: "scalar" } },
    }, { parameters: { Count: 7 } });
  } finally {
    client.dispose();
  }
}
