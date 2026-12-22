import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

function requireThat(condition, message) {
  if (!condition) throw new Error(message);
}

const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
const nonnegative = value => Number.isFinite(value) && value >= 0;
const scalar = value => value === null || typeof value === "string" ||
  typeof value === "boolean" || Number.isFinite(value);

function indexCases(cases, source) {
  requireThat(Array.isArray(cases) && cases.length, `${source}: expected a nonempty case list`);
  const index = new Map();
  for (const entry of cases) {
    requireThat(typeof entry?.id === "string" && entry.id.trim(), `${source}: invalid case id`);
    requireThat(!index.has(entry.id), `${source}: duplicate case ${entry.id}`);
    index.set(entry.id, entry);
  }
  return index;
}

// Overlapping tolerance windows can make a greedy first match reject a valid multiset.
function matchesUnordered(expected, actual, equal) {
  const owners = new Map();
  function assign(row, seen) {
    return actual.some((candidate, i) => {
      if (seen.has(i) || !equal(row, candidate)) return false;
      seen.add(i);
      if (owners.has(i) && !assign(owners.get(i), seen)) return false;
      owners.set(i, row);
      return true;
    });
  }
  return expected.every(row => assign(row, new Set()));
}

function withinTolerance(expected, actual, tolerance) {
  if (expected === actual) return true;
  if (expected === null || actual === null || tolerance === 0) return false;

  // Subtract the round-trip decimals at a common scale, not their binary approximations.
  const decimals = [expected, actual, tolerance].map(value => {
    const [mantissa, exponent = "0"] = String(value).split("e");
    const [whole, fraction = ""] = mantissa.split(".");
    return { digits: BigInt(whole + fraction), power: Number(exponent) - fraction.length };
  });
  const scale = Math.min(...decimals.map(value => value.power));
  const [a, b, limit] = decimals.map(({ digits, power }) => digits * 10n ** BigInt(power - scale));
  return a - b <= limit && b - a <= limit;
}

function compare({ keys, measures, ordered, control, rows }, actual) {
  requireThat(Array.isArray(keys) && object(measures) && Object.keys(measures).length &&
    Object.values(measures).every(nonnegative) && typeof ordered === "boolean", "invalid comparison policy");
  const columns = [...keys, ...Object.keys(measures)];
  requireThat(columns.every(name => typeof name === "string" && name.trim()) &&
    new Set(columns).size === columns.length, "invalid or overlapping columns");
  requireThat(Array.isArray(rows) && Array.isArray(actual), "missing rows");
  if (control === "intentionalEmpty") {
    requireThat(!rows.length && !actual.length, "expected intentional empty result");
    return;
  }
  requireThat(control === "positive" && rows.length && actual.length, "expected nonempty positive control");
  requireThat(rows.length === actual.length, "row count mismatch");
  const valid = row => object(row) && Object.keys(row).length === columns.length &&
    columns.every(name => Object.hasOwn(row, name)) && keys.every(key => scalar(row[key])) &&
    Object.keys(measures).every(name => row[name] === null || Number.isFinite(row[name]));
  requireThat(rows.every(valid) && actual.every(valid), "invalid row columns or types");
  const equal = (a, b) => keys.every(key => a[key] === b[key]) &&
    Object.entries(measures).every(([name, tolerance]) =>
      withinTolerance(a[name], b[name], tolerance));
  if (ordered) {
    rows.forEach((row, i) => requireThat(equal(row, actual[i]), `ordered row ${i + 1} mismatch`));
  } else {
    requireThat(matchesUnordered(rows, actual, equal), "key, multiplicity or measure mismatch");
  }
}

export function verify(manifest, artifact) {
  requireThat(typeof manifest?.artifactId === "string" && manifest.artifactId.trim() &&
    manifest.artifactId === artifact?.artifactId, "artifact identity mismatch");
  const expected = indexCases(manifest.cases, "manifest");
  const records = indexCases(artifact.records, "artifact");
  requireThat([...expected.values()].some(entry => entry.control === "positive"), "missing positive control");
  for (const id of records.keys()) requireThat(expected.has(id), `unexpected case ${id}`);
  const cases = [];
  for (const [id, spec] of expected) {
    const record = records.get(id);
    requireThat(record, `missing case ${id}`);
    const { skipped, checks, appliedStrategy, requestCount, clientTtqMs, serverDurationMs } = record;
    requireThat(typeof skipped === "boolean", `${id}: missing or invalid skip status`);
    requireThat(!skipped, `${id}: required case skipped`);
    requireThat(Array.isArray(spec.requiredChecks) && spec.requiredChecks.length && object(checks),
      `${id}: missing required checks`);
    for (const name of spec.requiredChecks) {
      requireThat(typeof name === "string" && name.trim() && Object.hasOwn(checks, name) &&
        checks[name] === true, `${id}: required check ${name} must be true`);
    }
    requireThat(typeof appliedStrategy === "string" && appliedStrategy.trim() &&
      Number.isSafeInteger(requestCount) && requestCount >= 0 && nonnegative(clientTtqMs) &&
      (serverDurationMs == null || nonnegative(serverDurationMs)), `${id}: invalid interaction metrics`);
    try {
      compare(spec, record.rows);
    } catch (error) {
      throw new Error(`${id}: ${error.message}`, { cause: error });
    }
    cases.push({ id, control: spec.control, rowCount: record.rows.length, skipped,
      appliedStrategy, requestCount, clientTtqMs, serverDurationMs: serverDurationMs ?? null });
  }
  return { artifactId: artifact.artifactId, pass: true, cases };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const read = path => JSON.parse(readFileSync(path, "utf8"));
  let artifact;
  try {
    requireThat(process.argv.length === 2 || process.argv.length === 4,
      "usage: node verify.mjs [manifest.json artifact.json]");
    const manifest = read(process.argv[2] ?? new URL("manifest.json", import.meta.url));
    artifact = read(process.argv[3] ?? new URL("synthetic.json", import.meta.url));
    console.log(JSON.stringify(verify(manifest, artifact), null, 2));
  } catch (error) {
    console.error(JSON.stringify({ artifactId: artifact?.artifactId ?? null, pass: false, error: error.message }));
    process.exitCode = 1;
  }
}
