// SPDX-License-Identifier: AGPL-3.0-or-later
export function apiCall(
  base: string,
  token: string,
  method: string,
  path: string,
  body?: unknown,
  timeoutMs?: number,
): Promise<{ status: number | undefined; body: string; json: unknown }>;
