// Match Core's identifier key: simple uppercase, without expansions or non-ASCII to ASCII folding.
export function identifierKey(name: string) {
  return Array.from(name, c => {
    const upper = c.toUpperCase();
    if (c <= "\x7f") return upper;
    if (/^[\u1f80-\u1f87\u1f90-\u1f97\u1fa0-\u1fa7]$/.test(c)) return String.fromCharCode(c.charCodeAt(0) + 8);
    if (/^[\u1fb3\u1fc3\u1ff3]$/.test(c)) return String.fromCharCode(c.charCodeAt(0) + 9);
    return upper > "\x7f" && [...upper].length === 1 ? upper : c;
  }).join("");
}
