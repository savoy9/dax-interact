function report(error: unknown) {
  console.error("dax-interact observer failed", error);
}

export function notify<T>(observer: ((value: T) => unknown) | undefined, value: T) {
  try {
    const result = observer?.(value);
    if (result && typeof result === "object" && "then" in result) void Promise.resolve(result).catch(report);
  } catch (error) { report(error); }
}
