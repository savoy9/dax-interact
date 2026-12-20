export function defaultRuntimeUrl() {
  return new URL(/* @vite-ignore */ "./_framework/dotnet.js", import.meta.url).href;
}
