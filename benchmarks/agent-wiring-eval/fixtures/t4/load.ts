import type { Request, Result } from "./controls";

export async function load(_dax: string, _request: Request): Promise<Result> {
  throw new Error("Advanced interactions are not wired yet.");
}
