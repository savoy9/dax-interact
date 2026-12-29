// Canonical base-ten rationals keep exact keys and inclusive tolerance boundaries.
export interface Decimal { n: bigint; d: bigint }
const zero = { n: 0n, d: 1n };

export function decimal(value: unknown): Decimal | undefined {
  if (typeof value === "bigint") return { n: value, d: 1n };
  if (typeof value === "number" && Number.isFinite(value)) value = String(value);
  if (typeof value !== "string" || value.length > 1024) return;
  const match = /^([+-]?)(\d+)(?:\.(\d+))?(?:[eE]([+-]?\d+))?$/.exec(value);
  if (!match) return;
  const [, sign, whole, fraction = "", exponent = "0"] = match;
  if (Math.abs(Number(exponent)) > 1024) return;
  const digits = whole + fraction, significant = digits.replace(/0+$/, "");
  if (!significant) return zero;
  const power = Number(exponent) - fraction.length + digits.length - significant.length;
  const n = BigInt(sign + significant);
  return power >= 0 ? { n: n * 10n ** BigInt(power), d: 1n } : { n, d: 10n ** BigInt(-power) };
}

export function exactNumber(value: unknown, type: "wholeNumber" | "fixedDecimal") {
  if (typeof value === "number" && !Number.isSafeInteger(value)) return;
  const parsed = decimal(value);
  const scale = type === "wholeNumber" ? 1n : 10000n;
  if (!parsed || parsed.d > scale) return;
  const ticks = parsed.n * (scale / parsed.d);
  if (BigInt.asIntN(64, ticks) === ticks) return parsed;
}
